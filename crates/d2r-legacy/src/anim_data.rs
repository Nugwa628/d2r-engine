//! Classic Diablo II `AnimData.d2` animation timing and action-frame parser
//! (`data/global/animdata.d2`).
//!
//! `AnimData.d2` stores per-COF animation metadata across 256 hash buckets.
//! Each bucket begins with a little-endian `u32` record count followed by
//! `count` fixed 160-byte records:
//! - `0..8`: NUL-padded ASCII COF name (without `.cof`, e.g. `SOTNHTH`, `FAA1HTH`)
//! - `8..12`: `u32` frames per direction
//! - `12..16`: `u32` animation speed in 8.8 fixed-point (`256 == 1.0` frame per 25 Hz tick = `25.0 fps`)
//! - `16..160`: `[u8; 144]` per-frame action/trigger event flags (`0` = none, `1` = attack,
//!   `2` = missile/cast release, `3` = sound, `4` = skill/special)

use crate::{read_u32_le, LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::HashMap;

/// Default CASC path of the classic animation metadata table.
pub const ANIM_DATA_PATH: &str = "data/global/animdata.d2";

/// Fixed number of hash buckets in `AnimData.d2`.
pub const ANIM_DATA_BUCKETS: usize = 256;

/// Exact binary byte length of one `AnimData.d2` record.
pub const ANIM_DATA_RECORD_BYTES: usize = 160;

/// Number of per-frame event trigger flag bytes stored in each record.
pub const ANIM_DATA_FLAGS_LEN: usize = 144;

/// Classic Diablo II simulation tick frequency in frames per second.
pub const CLASSIC_TICK_HZ: f32 = 25.0;

/// Fixed-point 8.8 unit speed (`256 == 25.0 fps`).
pub const BASE_ANIM_SPEED: u32 = 256;

/// Classic Diablo II COF-name hash used to select one of the 256 `AnimData.d2` buckets.
///
/// Sums the uppercase ASCII bytes of the first up to 8 characters modulo 256.
#[inline]
pub fn cof_name_hash(cof_name: &str) -> u8 {
    let trimmed = strip_cof_extension(cof_name.trim());
    trimmed
        .bytes()
        .take(8)
        .take_while(|&b| b != 0)
        .fold(0u8, |acc, b| acc.wrapping_add(b.to_ascii_uppercase()))
}

/// Decoded meaning of a classic `AnimData.d2` per-frame trigger byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimEventKind {
    None,
    Attack,
    Missile,
    Sound,
    Skill,
    Other(u8),
}

impl AnimEventKind {
    /// Classifies a raw `AnimData.d2` trigger byte.
    #[inline]
    pub const fn from_flag(flag: u8) -> Self {
        match flag {
            0 => Self::None,
            1 => Self::Attack,
            2 => Self::Missile,
            3 => Self::Sound,
            4 => Self::Skill,
            other => Self::Other(other),
        }
    }
}

/// One parsed 160-byte record from `AnimData.d2`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimDataRecord {
    /// Uppercase ASCII COF stem (up to 8 characters, e.g. `"SOTNHTH"`).
    pub cof_name: String,
    /// Number of animation frames per direction.
    pub frames_per_dir: u32,
    /// Fixed-point 8.8 animation speed (`256 == 25.0 fps`).
    pub anim_speed: u32,
    /// Per-frame event trigger bytes (`0` = no trigger).
    pub frame_flags: [u8; ANIM_DATA_FLAGS_LEN],
}

impl AnimDataRecord {
    /// Playback frame rate in frames per second (`anim_speed == 256` yields `25.0` fps).
    #[inline]
    pub fn fps(&self) -> f32 {
        CLASSIC_TICK_HZ * (self.anim_speed as f32) / (BASE_ANIM_SPEED as f32)
    }

    /// Total duration of one complete animation cycle in seconds (`0.0` if zero frames or speed).
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        let fps = self.fps();
        if self.frames_per_dir == 0 || fps <= 0.0 {
            0.0
        } else {
            (self.frames_per_dir as f32) / fps
        }
    }

    /// Returns the raw trigger flag byte at `frame` (`0` if out of range).
    #[inline]
    pub fn frame_flag(&self, frame: usize) -> u8 {
        self.frame_flags.get(frame).copied().unwrap_or(0)
    }

    /// Returns all `(frame_index, flag)` pairs where `flag != 0`.
    pub fn action_frames(&self) -> Vec<(usize, u8)> {
        let limit = if self.frames_per_dir == 0 {
            ANIM_DATA_FLAGS_LEN
        } else {
            (self.frames_per_dir as usize).min(ANIM_DATA_FLAGS_LEN)
        };
        self.frame_flags[..limit]
            .iter()
            .enumerate()
            .filter_map(|(idx, &flag)| (flag != 0).then_some((idx, flag)))
            .collect()
    }

    /// Returns the indices of all frames with a non-zero trigger flag.
    pub fn action_frame_indices(&self) -> Vec<usize> {
        self.action_frames()
            .into_iter()
            .map(|(idx, _)| idx)
            .collect()
    }

    /// Returns the first `(frame_index, flag)` trigger event in this animation, if any.
    pub fn first_action_frame(&self) -> Option<(usize, u8)> {
        let limit = if self.frames_per_dir == 0 {
            ANIM_DATA_FLAGS_LEN
        } else {
            (self.frames_per_dir as usize).min(ANIM_DATA_FLAGS_LEN)
        };
        self.frame_flags[..limit]
            .iter()
            .enumerate()
            .find_map(|(idx, &flag)| (flag != 0).then_some((idx, flag)))
    }

    /// Advances the frame index for `elapsed_s` seconds using this record's `frames_per_dir` and `anim_speed`.
    #[inline]
    pub fn advance_frame(&self, elapsed_s: f32, looping: bool) -> usize {
        advance_frame(elapsed_s, self.frames_per_dir, self.anim_speed, looping)
    }

    /// Advances the frame index with an animation-rate percentage modifier (e.g. `100` = base,
    /// `130` = +30% IAS/FCR, `50` = chilled slow).
    #[inline]
    pub fn advance_frame_with_rate(
        &self,
        elapsed_s: f32,
        rate_percent: u32,
        looping: bool,
    ) -> usize {
        advance_frame_with_rate(
            elapsed_s,
            self.frames_per_dir,
            self.anim_speed,
            rate_percent,
            looping,
        )
    }
}

/// Advances a classic 2D animation frame index from `elapsed_s` (seconds) using Diablo II's
/// 25 Hz fixed-point 8.8 speed (`256 == 25.0 fps`).
///
/// - Returns `0` when `frames_per_dir <= 1`, `anim_speed == 0`, or `elapsed_s <= 0.0` (or non-finite).
/// - When `looping` is `true`, wraps modulo `frames_per_dir`.
/// - When `looping` is `false`, clamps to `frames_per_dir - 1`.
#[inline]
pub fn advance_frame(
    elapsed_s: f32,
    frames_per_dir: u32,
    anim_speed: u32,
    looping: bool,
) -> usize {
    if frames_per_dir <= 1 || anim_speed == 0 || !elapsed_s.is_finite() || elapsed_s <= 0.0 {
        return 0;
    }
    let fps = f64::from(CLASSIC_TICK_HZ) * f64::from(anim_speed) / f64::from(BASE_ANIM_SPEED);
    let total = (f64::from(elapsed_s) * fps + 1e-6).floor();
    if !total.is_finite() || total <= 0.0 {
        return 0;
    }
    let frame_count = u64::from(frames_per_dir);
    let step = total as u64;
    if looping {
        (step % frame_count) as usize
    } else {
        step.min(frame_count - 1) as usize
    }
}

/// Advances a classic 2D animation frame index with a percentage speed modifier (`100` = unmodified).
///
/// Computes `effective_speed = (anim_speed * rate_percent) / 100` in integer Q8 math matching
/// Diablo II's per-tick step scaling, clamped to at least `1` when `anim_speed > 0` and `rate_percent > 0`.
#[inline]
pub fn advance_frame_with_rate(
    elapsed_s: f32,
    frames_per_dir: u32,
    anim_speed: u32,
    rate_percent: u32,
    looping: bool,
) -> usize {
    if anim_speed == 0 || rate_percent == 0 {
        return 0;
    }
    let scaled = ((u64::from(anim_speed) * u64::from(rate_percent)) / 100).max(1);
    let effective = scaled.min(u64::from(u32::MAX)) as u32;
    advance_frame(elapsed_s, frames_per_dir, effective, looping)
}

/// Returns the number of 25 Hz game ticks required to complete `frames_per_dir` at Q8 `anim_speed`.
#[inline]
pub fn ticks_for_animation(frames_per_dir: u32, anim_speed: u32) -> u32 {
    if frames_per_dir == 0 || anim_speed == 0 {
        return 0;
    }
    let q8_frames = u64::from(frames_per_dir) * u64::from(BASE_ANIM_SPEED);
    let ticks = q8_frames.div_ceil(u64::from(anim_speed));
    ticks.min(u64::from(u32::MAX)) as u32
}

/// Parsed classic `AnimData.d2` lookup table providing O(1) case-insensitive COF lookups.
#[derive(Clone, Debug)]
pub struct AnimDataTable {
    records: HashMap<String, AnimDataRecord>,
    bucket_counts: [u32; ANIM_DATA_BUCKETS],
}

impl Default for AnimDataTable {
    fn default() -> Self {
        Self::new()
    }
}

impl AnimDataTable {
    /// Creates an empty [`AnimDataTable`].
    pub fn new() -> Self {
        Self {
            records: HashMap::new(),
            bucket_counts: [0u32; ANIM_DATA_BUCKETS],
        }
    }

    /// Parses a binary `AnimData.d2` buffer containing 256 hash buckets.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut offset = 0usize;
        let mut bucket_counts = [0u32; ANIM_DATA_BUCKETS];
        let mut records = HashMap::new();

        for (bucket_idx, slot) in bucket_counts.iter_mut().enumerate() {
            let count = read_u32_le(bytes, offset)?;
            offset += 4;
            *slot = count;

            let bucket_bytes = (count as usize)
                .checked_mul(ANIM_DATA_RECORD_BYTES)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "AnimData.d2",
                    detail: format!("bucket {bucket_idx} record count overflow ({count})"),
                })?;
            let end = offset
                .checked_add(bucket_bytes)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "AnimData.d2",
                    detail: format!("bucket {bucket_idx} byte offset overflow"),
                })?;
            if end > bytes.len() {
                return Err(LegacyError::Truncated {
                    offset,
                    expected: end,
                    actual: bytes.len(),
                });
            }

            for _ in 0..count {
                let rec = &bytes[offset..offset + ANIM_DATA_RECORD_BYTES];
                let name_end = rec[..8].iter().position(|&b| b == 0).unwrap_or(8);
                let cof_name = String::from_utf8_lossy(&rec[..name_end])
                    .trim()
                    .to_ascii_uppercase();
                let frames_per_dir = read_u32_le(rec, 8)?;
                let anim_speed = read_u32_le(rec, 12)?;
                let mut frame_flags = [0u8; ANIM_DATA_FLAGS_LEN];
                frame_flags.copy_from_slice(&rec[16..160]);

                if !cof_name.is_empty() {
                    records.insert(
                        cof_name.clone(),
                        AnimDataRecord {
                            cof_name,
                            frames_per_dir,
                            anim_speed,
                            frame_flags,
                        },
                    );
                }
                offset += ANIM_DATA_RECORD_BYTES;
            }
        }

        Ok(Self {
            records,
            bucket_counts,
        })
    }

    /// Loads and parses `data/global/animdata.d2` from installed CASC game files.
    pub fn load_from_gamefiles(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(ANIM_DATA_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: ANIM_DATA_PATH.to_owned(),
                detail: e.0,
            })?;
        Self::parse(&bytes)
    }

    /// Inserts or replaces a single record (useful for synthetic tests).
    pub fn insert(&mut self, mut record: AnimDataRecord) {
        record.cof_name = strip_cof_extension(record.cof_name.trim()).to_ascii_uppercase();
        if record.cof_name.is_empty() {
            return;
        }
        let bucket = usize::from(cof_name_hash(&record.cof_name));
        if !self.records.contains_key(&record.cof_name) {
            self.bucket_counts[bucket] = self.bucket_counts[bucket].saturating_add(1);
        }
        self.records.insert(record.cof_name.clone(), record);
    }

    /// Fast case-insensitive lookup by COF stem (e.g. `"SOTNHTH"`, `"sotnhth"`, or `"sotnhth.cof"`).
    pub fn get(&self, cof_name: &str) -> Option<&AnimDataRecord> {
        let trimmed = strip_cof_extension(cof_name.trim());
        if trimmed.is_empty() || trimmed.len() > 8 {
            return None;
        }
        let mut buf = [0u8; 8];
        for (dst, src) in buf.iter_mut().zip(trimmed.bytes()) {
            *dst = src.to_ascii_uppercase();
        }
        let key = std::str::from_utf8(&buf[..trimmed.len()]).ok()?;
        self.records.get(key)
    }

    /// Looks up a unit animation by `(token, mode, weapon_class)` (e.g. `("so", "tn", "stf")`).
    pub fn get_unit(
        &self,
        token: &str,
        mode: &str,
        weapon_class: &str,
    ) -> Option<&AnimDataRecord> {
        let t = token.trim();
        let m = mode.trim();
        let w = weapon_class.trim();
        let total = t.len() + m.len() + w.len();
        if total == 0 || total > 8 {
            return None;
        }
        let mut buf = [0u8; 8];
        let mut pos = 0usize;
        for part in [t, m, w] {
            for b in part.bytes() {
                buf[pos] = b.to_ascii_uppercase();
                pos += 1;
            }
        }
        let key = std::str::from_utf8(&buf[..pos]).ok()?;
        self.records.get(key)
    }

    /// Number of unique COF records indexed in this table.
    #[inline]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when no COF records are loaded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Returns the parsed record count of each of the 256 hash buckets.
    #[inline]
    pub fn bucket_counts(&self) -> &[u32; ANIM_DATA_BUCKETS] {
        &self.bucket_counts
    }

    /// Iterates over all `(cof_name, record)` pairs in the table.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &AnimDataRecord)> {
        self.records.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Serializes this table back into the standard 256-bucket binary `AnimData.d2` format.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut buckets: [Vec<&AnimDataRecord>; ANIM_DATA_BUCKETS] =
            std::array::from_fn(|_| Vec::new());
        for rec in self.records.values() {
            let h = usize::from(cof_name_hash(&rec.cof_name));
            buckets[h].push(rec);
        }
        for bucket in &mut buckets {
            bucket.sort_unstable_by(|a, b| a.cof_name.cmp(&b.cof_name));
        }

        let total_bytes = ANIM_DATA_BUCKETS * 4 + self.records.len() * ANIM_DATA_RECORD_BYTES;
        let mut out = Vec::with_capacity(total_bytes);
        for bucket in &buckets {
            out.extend_from_slice(&(bucket.len() as u32).to_le_bytes());
            for rec in bucket {
                let mut raw = [0u8; ANIM_DATA_RECORD_BYTES];
                let name_bytes = rec.cof_name.as_bytes();
                let copy_len = name_bytes.len().min(8);
                raw[..copy_len].copy_from_slice(&name_bytes[..copy_len]);
                raw[8..12].copy_from_slice(&rec.frames_per_dir.to_le_bytes());
                raw[12..16].copy_from_slice(&rec.anim_speed.to_le_bytes());
                raw[16..160].copy_from_slice(&rec.frame_flags);
                out.extend_from_slice(&raw);
            }
        }
        out
    }
}

#[inline]
fn strip_cof_extension(s: &str) -> &str {
    match s.as_bytes().get(s.len().saturating_sub(4)..) {
        Some(tail) if s.len() > 4 && tail.eq_ignore_ascii_case(b".cof") => &s[..s.len() - 4],
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_cof_extension_handles_ascii_and_multibyte_boundaries() {
        assert_eq!(strip_cof_extension("sotnhth.cof"), "sotnhth");
        assert_eq!(strip_cof_extension("SOTNHTH.COF"), "SOTNHTH");
        assert_eq!(strip_cof_extension(".cof"), ".cof");
        // Multi-byte UTF-8 where len - 4 falls inside a multi-byte character; must not panic.
        assert_eq!(strip_cof_extension("a\u{00e9}xyz"), "a\u{00e9}xyz");
        assert_eq!(strip_cof_extension("\u{1F600}ab"), "\u{1F600}ab");
        let table = AnimDataTable::new();
        assert!(table.get("a\u{00e9}xyz").is_none());
        assert_eq!(cof_name_hash("sotnhth.cof"), cof_name_hash("SOTNHTH"));
    }
}
