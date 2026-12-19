//! hitch crowd cut 1: one frame bank per donor and frame instead of one per unit (same bytes on every
//! root a draw reads).
//!
//! A unit's frame bank is the canonical setter (`MapEnvironment::bank_unit`) over its source bank
//! (`actor_source_bank`: the donor window's bank with the unit's world rows and tangent sign in root 0). The setter's
//! output outside root 0 depends only on the source bank outside root 0, the frame and the environment rows; inside
//! root 0 it writes only the normal rows (128..176) from the root-0 world (the setter's own `patch_ranges`, guarded by
//! its `unchanged_outside_patch_ranges` check). So every unit of one donor shares roots 1..27 of the frame bank, and
//! the unit's root 0 is its source root 0 with the world rows, the tangent sign and the normal rows
//! `transpose(inverse(world, zero translation)) x vr`, with `vr` the frame's reflected view the setter wrote into
//! root 3 (+80). [`unit_root0`] makes that root with the setter's operations; the CPU test below compares it, and
//! roots 1..27, with the full per-unit setter for many worlds.
//!
//! The draw binds root 0 (group 0 binding 0) at the unit's own 1.5 KB slot and every other root at the donor's
//! shared bank (dynamic offsets). Off: `D2R_SHARED_BANK=0` (every unit stages its whole bank as before).
use crate::{Error, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Bytes of one root (constant buffer) of the 28-root bank.
pub const ROOT: usize = 1536;
/// Root 3 (VS CB3) offset of the setter's reflected view `vr` (`patch_bank45_numerical`: stage 0, +80).
pub const VR_AT: usize = 3 * ROOT + 80;

static ON: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 on, 2 off

/// The shared bank is used unless `D2R_SHARED_BANK=0`.
pub fn on() -> bool {
    match ON.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::env::var("D2R_SHARED_BANK").map_or(true, |v| v.trim() != "0");
            ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}



/// Switch the shared bank on / off.
pub fn set_on(on: bool) {
    ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

fn need(ok: bool, what: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Invalid(format!("shared_bank: {what}"))) }
}

/// Zero-allocation stack-buffer root-0 builder using a precomputed normal transpose (byte-for-byte identical to `patch_map_bank45`).
pub fn root0_with_transpose_into(
    source_root0: &[u8],
    transpose: &[f32; 16],
    frame_bank: &[u8],
    r: &mut [u8; ROOT],
) -> Result<()> {
    need(source_root0.len() >= ROOT && frame_bank.len() == crate::map_terrain::BANK_BYTES, "one source root 0 and a whole28 frame bank")?;
    r.copy_from_slice(&source_root0[..ROOT]);
    let vr: [f32; 16] = std::array::from_fn(|i| f32::from_le_bytes(frame_bank[VR_AT + i * 4..VR_AT + i * 4 + 4].try_into().unwrap()));
    let normal = d2r_animation::multiply(transpose, &vr);
    need(normal.iter().all(|v| v.is_finite()), "Rock frame transform overflow")?;
    for row in 0..3 {
        for c in 0..3 {
            let o = 128 + row * 16 + c * 4;
            r[o..o + 4].copy_from_slice(&normal[row * 4 + c].to_le_bytes());
        }
        r[140 + row * 16..144 + row * 16].fill(0);
    }
    Ok(())
}

/// Zero-allocation stack-buffer variant of [`unit_root0`] (byte-for-byte identical).
pub fn unit_root0_into(source_root0: &[u8], world: &[f32; 16], frame_bank: &[u8], r: &mut [u8; ROOT]) -> Result<()> {
    need(source_root0.len() >= ROOT && frame_bank.len() == crate::map_terrain::BANK_BYTES, "one source root 0 and a whole28 frame bank")?;
    r.copy_from_slice(&source_root0[..ROOT]);
    // actor_source_bank: world rows 0..3, tangent sign (row 16).
    for (k, v) in world.iter().enumerate() {
        r[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    let at = crate::map_standard::TANGENT_SIGN_AT;
    r[at..at + 4].copy_from_slice(&crate::map_standard::tangent_sign(crate::map_standard::mirror_selector(world)).to_le_bytes());
    // The setter: normal = transpose(inverse(world, zero translation)) x vr; rows 0..2 at +128, pad 0.
    let transpose = crate::standard_rock_component::source_bank_normal_transpose(r)?;
    let vr: [f32; 16] = std::array::from_fn(|i| f32::from_le_bytes(frame_bank[VR_AT + i * 4..VR_AT + i * 4 + 4].try_into().unwrap()));
    let normal = d2r_animation::multiply(&transpose, &vr);
    need(normal.iter().all(|v| v.is_finite()), "Rock frame transform overflow")?;
    for row in 0..3 {
        for c in 0..3 {
            let o = 128 + row * 16 + c * 4;
            r[o..o + 4].copy_from_slice(&normal[row * 4 + c].to_le_bytes());
        }
        r[140 + row * 16..144 + row * 16].fill(0);
    }
    Ok(())
}

/// The unit's root 0 of its full frame bank: `source_root0` (the donor's root 0, as bound) with `world` and its
/// tangent sign written as `actor_source_bank` does, and the normal rows as the setter computes them, `vr` read
/// from `frame_bank` (any unit's frame bank of the same frame).
pub fn unit_root0(source_root0: &[u8], world: &[f32; 16], frame_bank: &[u8]) -> Result<Vec<u8>> {
    let mut r = [0u8; ROOT];
    unit_root0_into(source_root0, world, frame_bank, &mut r)?;
    Ok(r.to_vec())
}

/// Root 0 of a terrain window's full frame bank when its roots 1..27 equal another
/// already-patched window's roots 1..27 in the same frame: keeps `source_root0[..ROOT]` (world
/// rows + tangent sign already in place) and writes only the setter's normal rows (128..176) using
/// `vr` from `frame_bank` (root 3 +80). Byte-for-byte identical to `patch_map_bank45`.
pub fn terrain_root0(source_root0: &[u8], frame_bank: &[u8]) -> Result<Vec<u8>> {
    need(source_root0.len() >= ROOT && frame_bank.len() == crate::map_terrain::BANK_BYTES, "one terrain source root 0 and a whole28 frame bank")?;
    let mut r = source_root0[..ROOT].to_vec();
    let transpose = crate::standard_rock_component::source_bank_normal_transpose(&r)?;
    let vr: [f32; 16] = std::array::from_fn(|i| f32::from_le_bytes(frame_bank[VR_AT + i * 4..VR_AT + i * 4 + 4].try_into().unwrap()));
    let normal = d2r_animation::multiply(&transpose, &vr);
    need(normal.iter().all(|v| v.is_finite()), "Terrain frame transform overflow")?;
    for row in 0..3 {
        for c in 0..3 {
            let o = 128 + row * 16 + c * 4;
            r[o..o + 4].copy_from_slice(&normal[row * 4 + c].to_le_bytes());
        }
        r[140 + row * 16..144 + row * 16].fill(0);
    }
    Ok(r)
}

/// The whole frame bank of a unit (the shared bank with the unit's root 0), for the consumers that take a bank.
pub fn full(shared: &[u8], root0: &[u8]) -> Vec<u8> {
    let mut b = shared.to_vec();
    b[..ROOT].copy_from_slice(&root0[..ROOT]);
    b
}

/// One donor's shared frame bank of this frame: its source roots 1..27, the bank, its ring offset.
pub struct Shared {
    source_tail: Vec<u8>,
    /// Crowd cut 10: the caller's tail token of the source the bank was built from (see [`Frame::get_known`]).
    token: Option<u64>,
    pub bank: Arc<Vec<u8>>,
    pub offset: u32,
}

/// The shared banks of one stage (one frame), by donor key.
#[derive(Default)]
pub struct Frame {
    banks: Vec<(String, Shared)>,
    /// Units staged through a shared bank / banks built this stage.
    pub units: u64,
    pub built: u64,
    /// Crowd cut 10: lookups answered by the tail token (no tail compare).
    pub known: u64,
}

/// hitch crowd cut 10: the distinct source tails (roots 1..27) of a kind's bound units, each with an id that is
/// never reused. A unit takes its id once per bind ([`Tails::id`], one tail compare per distinct tail); equal ids
/// are byte-equal tails, so the id is a valid [`Frame::get_known`] token for every later stage of that binding.
/// A bound source's tail never changes: `actor_source_bank` writes root 0 only, and a new binding takes a new id.
#[derive(Default)]
pub struct Tails {
    next: u64,
    tails: Vec<(u64, Box<[u8]>)>,
}

impl Tails {
    /// The id of `source[ROOT..]` (an existing entry with the same bytes, else a new one).
    pub fn id(&mut self, source: &[u8]) -> u64 {
        let tail = source.get(ROOT..).unwrap_or(&[]);
        if let Some((id, _)) = self.tails.iter().find(|(_, t)| **t == *tail) {
            return *id;
        }
        self.next += 1;
        self.tails.push((self.next, tail.into()));
        self.next
    }
    /// Keep only the entries `live` names (the ids bound units still hold).
    pub fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.tails.retain(|(id, _)| live(*id));
    }
    pub fn len(&self) -> usize {
        self.tails.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tails.is_empty()
    }
}

/// Crowd cut 10 switch `D2R_TAIL_ID` (same values as [`donor_roots_mode`]; A/B blocks on the same stage count):
/// a unit or model instance whose tail token equals its donor bank builder's takes the shared bank without the
/// per-unit 41 KB source tail compare. Off: every lookup compares the bytes (cut 1 as before).
pub fn tail_id_mode() -> u64 {
    static MODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(&std::env::var("D2R_TAIL_ID").unwrap_or_default());
        let what = match mode {
            0 => "OFF".to_string(),
            1 => "ON".to_string(),
            n => format!("in-run A/B: on / off every {n} monster stages"),
        };
        println!("906 hitch crowd cut 10 {what} (donor bank lookup by tail id, no per-unit tail compare; D2R_TAIL_ID=0 off, =ab<n> A/B)");
        mode
    })
}
/// Cut 10 uses tail tokens in this monster stage.
pub fn tail_id_on() -> bool {
    on_at(tail_id_mode(), DONOR_FRAME.load(Ordering::Relaxed))
}

impl Frame {
    /// loadperf Report 83: reset per-frame entries while keeping the backing `Vec` capacity
    /// across frames (used by `weaponcast::Held`).
    pub fn clear_keep_cap(&mut self) {
        self.banks.clear();
        self.units = 0;
        self.built = 0;
        self.known = 0;
    }

    /// The donor's shared bank for a unit whose bound source bank is `source`; `build` makes and stages it (the full
    /// setter over the unit's source bank) the first time. A unit whose source bank differs outside root 0 from the
    /// one the bank was built from (a donor window that changed under a bound unit) gets None: its whole bank is used.
    pub fn get(&mut self, donor: &str, source: &[u8], build: impl FnOnce() -> Result<(Vec<u8>, u32)>) -> Result<Option<(Arc<Vec<u8>>, u32)>> {
        self.get_known(donor, None, source, build)
    }

    /// [`Frame::get`] with a tail token (crowd cut 10). `token` is a caller-side identity of `source[ROOT..]`:
    /// two calls of one `Frame` with the same `Some(token)` MUST pass byte-equal tails. Then a unit whose token
    /// equals the builder's is given the bank without comparing its 41 KB tail again; any other case (no token, a
    /// different token) compares the bytes as `get` does, so the answer is always `get`'s.
    pub fn get_known(&mut self, donor: &str, token: Option<u64>, source: &[u8], build: impl FnOnce() -> Result<(Vec<u8>, u32)>) -> Result<Option<(Arc<Vec<u8>>, u32)>> {
        if let Some((_, s)) = self.banks.iter().find(|(k, _)| k == donor) {
            if token.is_some() && s.token == token {
                self.known += 1;
                return Ok(Some((s.bank.clone(), s.offset)));
            }
            return Ok((s.source_tail == source[ROOT..]).then(|| (s.bank.clone(), s.offset)));
        }
        let (bank, offset) = build()?;
        let s = Shared { source_tail: source[ROOT..].to_vec(), token, bank: Arc::new(bank), offset };
        let out = (s.bank.clone(), s.offset);
        self.banks.push((donor.to_owned(), s));
        self.built += 1;
        Ok(Some(out))
    }
}

/// A unit's staged bank: its whole bank (off, or no shared bank) or its root 0 over the donor's shared bank.
pub enum Unit {
    Full(Vec<u8>),
    Shared { root0: Vec<u8>, bank_offset: u32 },
}

impl Unit {
    /// Stage into the ring: (offset of the bank for roots 1..27, offset of root 0 when it has its own slot).
    pub fn stage(&self, ring: &mut crate::map_terrain::BankRing) -> Result<(u32, Option<u32>)> {
        match self {
            Unit::Full(b) => Ok((ring.stage(b)?, None)),
            Unit::Shared { root0, bank_offset } => Ok((*bank_offset, Some(ring.stage_root(root0)?))),
        }
    }
}

static FUR_ON: AtomicU8 = AtomicU8::new(0);

/// Crowd cut 3 (`map_hair` fur stage): a fur constant buffer (bank roots, donor root 20, root16) is written only
/// when its bytes differ from the bytes last written to it, unless `D2R_FUR_UNCHANGED=0`.
pub fn fur_unchanged_on() -> bool {
    match FUR_ON.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::env::var("D2R_FUR_UNCHANGED").map_or(true, |v| v.trim() != "0");
            FUR_ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// Write `bytes` to `buf` at 0 unless `last` (the bytes this sink last wrote to the whole buffer; empty = unknown)
/// equals them: the buffer then already holds them. `last` follows the write. Returns whether it wrote.
/// `track` false (switch off): always written, `last` cleared.
pub fn write_changed(queue: &mut dyn crate::upload::Write, buf: &wgpu::Buffer, last: &mut Vec<u8>, bytes: &[u8], track: bool) -> bool {
    let write = needs_write(last, bytes, track);
    if write {
        queue.write(buf, 0, bytes);
    }
    write
}

/// The decision of [`write_changed`] (pure): false when `last` holds `bytes`; otherwise `last` takes `bytes` (or is
/// cleared when not tracking) and the answer is true.
pub fn needs_write(last: &mut Vec<u8>, bytes: &[u8], track: bool) -> bool {
    if track && !last.is_empty() && last[..] == *bytes {
        return false;
    }
    last.clear();
    if track {
        last.extend_from_slice(bytes);
    }
    true
}

/// Crowd cut 6 switch `D2R_DONOR_ROOTS`: unset / anything else = on; "0" = off (the former per-unit buffers and
/// writes); "ab<n>" = in-run timing A/B (AUTHORED measurement aid): the fur binds the donor's buffers as when on,
/// and the monster stages [0, n) skip the per-unit writes, [n, 2n) make them again (the same bytes into the same
/// buffers), ... Read once. Cut 6 = the fur bank roots r3/r14/r15/r17/r24 in one buffer set per donor, written once
/// per stage, and the body root16 (PS CB2) written only when its bytes change.
pub fn donor_roots_mode() -> u64 {
    static MODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(&std::env::var("D2R_DONOR_ROOTS").unwrap_or_default());
        let what = match mode {
            0 => "OFF".to_string(),
            1 => "ON".to_string(),
            n => format!("in-run A/B: on / off every {n} monster stages"),
        };
        println!("906 hitch crowd cut 6 {what} (fur bank roots once per donor, body root16 only when changed; D2R_DONOR_ROOTS=0 off, =ab<n> A/B)");
        mode
    })
}
/// 0 off, 1 on, n >= 2 the A/B block length.
pub fn parse_mode(v: &str) -> u64 {
    match v.trim() {
        "0" => 0,
        v => v.strip_prefix("ab").and_then(|n| n.parse::<u64>().ok()).filter(|n| *n >= 2).unwrap_or(1),
    }
}
/// Whether `mode` skips the per-unit writes in monster stage `frame`.
pub fn on_at(mode: u64, frame: u64) -> bool {
    match mode {
        0 => false,
        1 => true,
        n => (frame / n) % 2 == 0,
    }
}
static DONOR_FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Cut 6 skips the per-unit writes in this monster stage (counted from the first stage that staged a unit).
pub fn donor_roots_on() -> bool {
    on_at(donor_roots_mode(), DONOR_FRAME.load(Ordering::Relaxed))
}
/// The end of one monster stage that staged `units` units (the A/B stage count).
pub fn donor_stage_end(units: usize) {
    if units > 0 {
        DONOR_FRAME.fetch_add(1, Ordering::Relaxed);
    }
}

/// Crowd cut 7 switch `D2R_FUR_STILL` (same values as [`donor_roots_mode`]; A/B blocks on the same stage count):
/// a fur whose pose did not change (a corpse) keeps its palettes instead of writing the same bytes again.
pub fn fur_still_mode() -> u64 {
    static MODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(&std::env::var("D2R_FUR_STILL").unwrap_or_default());
        let what = match mode {
            0 => "OFF".to_string(),
            1 => "ON".to_string(),
            n => format!("in-run A/B: on / off every {n} monster stages"),
        };
        println!("906 hitch crowd cut 7 {what} (fur palettes of an unchanged pose kept; D2R_FUR_STILL=0 off, =ab<n> A/B)");
        mode
    })
}
/// Cut 7 holds still palettes in this monster stage.
pub fn fur_still_on() -> bool {
    on_at(fur_still_mode(), DONOR_FRAME.load(Ordering::Relaxed))
}

/// Crowd cut 9 switch `D2R_FUR_ROWS` (same values as [`donor_roots_mode`]; A/B blocks on the same stage count):
/// a fur palette write covers only the mesh's used entries (current at 0, previous at entry 256) instead of the whole
/// 24 KB buffer, whose other entries hold the zeros the buffer was created with and are never written; the per-stage
/// null-read report is rebuilt only when its bank words change; the previous-pose copy reuses its allocation.
pub fn fur_rows_mode() -> u64 {
    static MODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(&std::env::var("D2R_FUR_ROWS").unwrap_or_default());
        let what = match mode {
            0 => "OFF".to_string(),
            1 => "ON".to_string(),
            n => format!("in-run A/B: on / off every {n} monster stages"),
        };
        println!("906 hitch crowd cut 9 {what} (fur palettes written as used rows, null-read report rebuilt only on change; D2R_FUR_ROWS=0 off, =ab<n> A/B)");
        mode
    })
}
/// Cut 9 writes fur palette rows only in this monster stage.
pub fn fur_rows_on() -> bool {
    on_at(fur_rows_mode(), DONOR_FRAME.load(Ordering::Relaxed))
}

/// Crowd cut 8 switch `D2R_UPLOAD_PUSH` (same values as [`donor_roots_mode`]; A/B blocks on the same stage count):
/// the monster stage's upload copy encoder becomes the frame's first encoder (its copies precede the shadow segment
/// and every reader in one command buffer, finished on a finisher thread) instead of being finished and submitted
/// on its own on the frame thread; its belt chunks are recalled after the frame's submit. Same copies, same order before
/// every reader. Only for a host that takes the encoder (`Cows::upload_push`).
pub fn upload_push_mode() -> u64 {
    static MODE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(&std::env::var("D2R_UPLOAD_PUSH").unwrap_or_default());
        let what = match mode {
            0 => "OFF".to_string(),
            1 => "ON".to_string(),
            n => format!("in-run A/B: on / off every {n} monster stages"),
        };
        println!("906 hitch crowd cut 8 {what} (monster upload copies at the head of the frame's first encoder, no own finish / submit; D2R_UPLOAD_PUSH=0 off, =ab<n> A/B)");
        mode
    })
}
pub fn upload_push_on() -> bool {
    on_at(upload_push_mode(), DONOR_FRAME.load(Ordering::Relaxed))
}
/// Cut 7 decision (pure). The fur palettes hold `palette(P, P)` when `*held` (P = `previous`, last stage's skin). They
/// are written unless `on`, `*held` and `skin` equal `previous` bit for bit. After the call `*held` says whether the
/// palettes hold `palette(skin, skin)` (the next stage's `previous` = this `skin`). Returns whether to write.
pub fn palette_write(previous: &[[f32; 16]], skin: &[[f32; 16]], held: &mut bool, on: bool) -> bool {
    let same = previous.len() == skin.len() && previous.iter().flatten().map(|v| v.to_bits()).eq(skin.iter().flatten().map(|v| v.to_bits()));
    let write = !(on && *held && same);
    *held = same;
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_terrain::BANK_BYTES;

    fn lcg(s: &mut u64) -> f32 {
        *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*s >> 40) as f32 / (1u64 << 24) as f32) * 2. - 1.
    }

    /// The shared bank's roots 1..27 and `unit_root0` equal the full per-unit setter output byte for byte, for many
    /// worlds (rotations, scales, mirrored, translations) over one donor; the environment patches applied after the
    /// setter (view direction, character darkness) lie outside root 0.
    #[cfg(feature = "map-shadow")] // perf feature-gate repair: the donor bank comes from map_actor
    #[test]
    fn shared_bank_and_unit_root0_equal_the_per_unit_setter() {
        let mut s = 0x1246u64;
        let mut donor: Vec<u8> = (0..BANK_BYTES / 4).flat_map(|_| lcg(&mut s).to_le_bytes()).collect();
        donor[16 * 1536 + 320..16 * 1536 + 324].copy_from_slice(&0u32.to_le_bytes());
        let cam = crate::map_terrain::OriginalCamera::gameplay([2300., 0., 220.]).unwrap().reversed_z().unwrap().with_extent([3840, 2160]).unwrap();
        let frame = cam.frame([2310., 0., 230.], 12.5);
        let sh: [u8; 144] = std::array::from_fn(|i| (i as u8).wrapping_mul(7) & 0x3f);
        let day: [u8; 80] = std::array::from_fn(|i| (i as u8).wrapping_mul(13) & 0x3f);
        let mut exposure = [0u8; 1568];
        exposure[1552..1556].copy_from_slice(&0.25f32.to_le_bytes());
        let setter = |src: &[u8]| crate::standard_rock_component::patch_map_bank45(src, &frame, &sh, &day, &exposure, true).unwrap();
        let world = |s: &mut u64, mirror: bool| -> [f32; 16] {
            let a = lcg(s) * 3.14159;
            let k = 0.5 + lcg(s).abs() * 2.;
            let m = if mirror { -k } else { k };
            [a.cos() * m, 0., a.sin() * k, 0., 0., k, 0., 0., -a.sin() * k, 0., a.cos() * k, 0., 2000. + lcg(s) * 500., lcg(s) * 3., 200. + lcg(s) * 200., 1.]
        };
        let first = crate::map_actor::actor_source_bank(&donor, &world(&mut s, false)).unwrap();
        let shared = setter(&first);
        let mut frame_bank = Frame::default();
        let built = frame_bank.get("donor", &first, || Ok((shared.clone(), 0))).unwrap().unwrap();
        for i in 0..64 {
            let w = world(&mut s, i % 5 == 4);
            let src = crate::map_actor::actor_source_bank(&donor, &w).unwrap();
            let want = setter(&src);
            let (bank, _) = frame_bank.get("donor", &src, || unreachable!()).unwrap().expect("same donor tail");
            assert_eq!(&want[ROOT..], &bank[ROOT..], "roots 1..27, world {i}");
            assert_eq!(&want[..ROOT], &unit_root0(&donor[..ROOT], &w, &bank).unwrap()[..], "root 0, world {i}");
            assert_eq!(full(&bank, &unit_root0(&donor[..ROOT], &w, &bank).unwrap()), want);
            let transpose = crate::standard_rock_component::source_bank_normal_transpose(&src).unwrap();
            let mut r0_fast = [0u8; ROOT];
            root0_with_transpose_into(&src[..ROOT], &transpose, &bank, &mut r0_fast).unwrap();
            assert_eq!(&r0_fast[..], &want[..ROOT], "precomputed transpose root 0, world {i}");
        }
        assert_eq!(built.0.len(), BANK_BYTES);
        // A changed donor tail is not shared.
        let mut other = first.clone();
        other[20 * 1536] ^= 1;
        assert!(frame_bank.get("donor", &other, || unreachable!()).unwrap().is_none());
        // The environment patches after the setter stay outside root 0.
        assert!(crate::map_environment::DIRECTION_AT >= ROOT && crate::map_environment::CHARACTER_DARKNESS_AT >= ROOT);
    }

    /// `terrain_root0` + `full` matches `patch_map_bank45` byte-for-byte for terrain windows
    /// that share roots 1..27 with different root-0 world matrices.
    #[test]
    fn terrain_root0_and_full_equal_per_window_setter() {
        let mut s = 0x1204u64;
        let mut base: Vec<u8> = (0..BANK_BYTES / 4).flat_map(|_| lcg(&mut s).to_le_bytes()).collect();
        base[16 * 1536 + 320..16 * 1536 + 324].copy_from_slice(&0u32.to_le_bytes());
        // Put an invertible affine world matrix in base root 0.
        let w0: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 100., 0., 200., 1.];
        for (k, v) in w0.iter().enumerate() {
            base[k * 4..k * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let cam = crate::map_terrain::OriginalCamera::gameplay([2300., 0., 220.]).unwrap().reversed_z().unwrap().with_extent([1920, 1080]).unwrap();
        let frame = cam.frame([2310., 0., 230.], 5.0);
        let sh: [u8; 144] = std::array::from_fn(|i| (i as u8).wrapping_mul(11) & 0x3f);
        let day: [u8; 80] = std::array::from_fn(|i| (i as u8).wrapping_mul(17) & 0x3f);
        let mut exposure = [0u8; 1568];
        exposure[1552..1556].copy_from_slice(&0.35f32.to_le_bytes());
        let setter = |src: &[u8]| crate::standard_rock_component::patch_map_bank45(src, &frame, &sh, &day, &exposure, true).unwrap();
        let patched0 = setter(&base);
        for i in 0..32 {
            let mut win = base.clone();
            let a = lcg(&mut s) * 3.14159;
            let k = 0.5 + lcg(&mut s).abs() * 2.0;
            let w: [f32; 16] = [a.cos() * k, 0., a.sin() * k, 0., 0., k, 0., 0., -a.sin() * k, 0., a.cos() * k, 0., 500. * i as f32, lcg(&mut s), 300. * i as f32, 1.];
            for (j, v) in w.iter().enumerate() {
                win[j * 4..j * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            let want = setter(&win);
            let r0 = terrain_root0(&win, &patched0).unwrap();
            let got = full(&patched0, &r0);
            assert_eq!(got, want, "terrain window {i} differed");
        }
    }

    /// Cut 7: a still pose writes its palettes once (current = previous), then holds them; any change writes.
    #[test]
    fn still_fur_palettes_are_held() {
        let a = vec![[1.0f32; 16]; 3];
        let mut b = a.clone();
        b[2][5] = 2.0;
        let mut z = a.clone();
        z[0][0] = -0.0;
        let mut zp = a.clone();
        zp[0][0] = 0.0;
        // (previous, skin) per stage, the bytes written = palette(skin, previous).
        let seq: Vec<(&[[f32; 16]], &[[f32; 16]], bool)> = vec![
            (&a, &a, true),   // first stage: nothing held yet
            (&a, &a, false),  // still: held
            (&a, &a, false),
            (&a, &b, true),   // moved
            (&b, &b, true),   // still again, but palette(b, a) is in the buffer
            (&b, &b, false),
            (&zp, &z, true),  // +0 / -0 differ in bytes
        ];
        let mut held = false;
        for (i, (p, s, want)) in seq.iter().enumerate() {
            assert_eq!(palette_write(p, s, &mut held, true), *want, "stage {i}");
        }
        // Off: every stage writes.
        let mut held = true;
        assert!(palette_write(&a, &a, &mut held, false) && palette_write(&a, &a, &mut held, false));
    }

    /// Cut 6 switch: off, on and the A/B blocks.
    #[test]
    fn donor_roots_mode_parses() {
        assert_eq!(parse_mode("0"), 0);
        assert_eq!(parse_mode(""), 1);
        assert_eq!(parse_mode("1"), 1);
        assert_eq!(parse_mode("ab1"), 1);
        assert_eq!(parse_mode("ab300"), 300);
        assert!(!on_at(0, 0) && on_at(1, 7));
        assert!(on_at(3, 0) && on_at(3, 2) && !on_at(3, 3) && !on_at(3, 5) && on_at(3, 6));
    }

    /// Cut 3: the skip decision only. A buffer gets a write whenever its bytes change, and the first stage always
    /// writes. The GPU side (a skipped write leaves the buffer holding the last written bytes) is checked on the GPU.
    #[test]
    fn unchanged_fur_constant_is_not_rewritten() {
        let seq: [&[u8]; 6] = [&[1, 2, 3, 4], &[1, 2, 3, 4], &[5, 6, 7, 8], &[5, 6, 7, 8], &[1, 2, 3, 4], &[1, 2, 3, 4]];
        let mut last = Vec::new();
        let mut image: Vec<u8> = vec![9, 9, 9, 9]; // the buffer's creation bytes (not tracked)
        let mut writes = 0;
        for b in seq {
            if needs_write(&mut last, b, true) {
                image.copy_from_slice(b);
                writes += 1;
            }
            assert_eq!(image, b);
        }
        assert_eq!(writes, 3);
        // Off: every stage writes and nothing is kept.
        let mut off = Vec::new();
        assert!(seq.iter().all(|b| needs_write(&mut off, b, false)) && off.is_empty());
    }

    /// Crowd cut 10: equal tails share an id, a different tail gets a new id that is not reused after `retain`, and
    /// `get_known` answers as `get` for every token case (same token, other token, none, changed tail).
    #[test]
    fn tail_ids_answer_as_the_tail_compare() {
        let mut s = 7u64;
        let a: Vec<u8> = (0..BANK_BYTES).map(|_| (lcg(&mut s) * 100.) as i8 as u8).collect();
        let mut a2 = a.clone();
        a2[..ROOT].fill(9); // another root 0, same tail
        let mut b = a.clone();
        b[ROOT + 77] ^= 1; // another tail
        let mut tails = Tails::default();
        let (ia, ia2, ib) = (tails.id(&a), tails.id(&a2), tails.id(&b));
        assert_eq!(ia, ia2);
        assert_ne!(ia, ib);
        assert_eq!(tails.len(), 2);
        tails.retain(|id| id == ia);
        assert_eq!(tails.len(), 1);
        let ib2 = tails.id(&b);
        assert!(ib2 != ib && ib2 != ia, "ids are never reused");
        for (token_b, source) in [(Some(ia), &a2), (Some(ib2), &a2), (None, &a2), (Some(ib2), &b), (None, &b)] {
            let mut plain = Frame::default();
            let mut known = Frame::default();
            let built = || Ok((vec![1u8; 4], 5u32));
            let p = plain.get("d", &a, built).unwrap().map(|x| x.1);
            let k = known.get_known("d", Some(ia), &a, built).unwrap().map(|x| x.1);
            assert_eq!(p, k);
            let p = plain.get("d", source, || unreachable!()).unwrap().map(|x| x.1);
            let k = known.get_known("d", token_b, source, || unreachable!()).unwrap().map(|x| x.1);
            assert_eq!(p, k, "token {token_b:?}");
        }
    }

    #[test]
    fn unit_root0_into_matches_vec() {
        let mut src = vec![0u8; crate::map_terrain::BANK_BYTES];
        let mut fb = vec![0u8; crate::map_terrain::BANK_BYTES];
        let id = [1f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        for (i, v) in id.iter().enumerate() {
            fb[VR_AT + i * 4..VR_AT + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        src[100..120].fill(0x5a);
        let world = [2f32, 0., 0., 0., 0., 1., 0., 0., 0., 0., -1.5, 0., 12., 3., -7., 1.];
        let v = unit_root0(&src, &world, &fb).unwrap();
        let mut stack = [0u8; ROOT];
        unit_root0_into(&src, &world, &fb, &mut stack).unwrap();
        assert_eq!(v.as_slice(), stack.as_slice());
    }
}
