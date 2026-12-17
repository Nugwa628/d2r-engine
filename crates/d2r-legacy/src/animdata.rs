use crate::{read_i32_le, LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::HashMap;

/// Default virtual asset path for the classic animation metadata table.
pub const ANIMDATA_PATH: &str = "data/global/animdata.d2";

/// Number of hash buckets in `animdata.d2`.
pub const ANIMDATA_BUCKETS: usize = 256;

/// Exact byte length of one `animdata.d2` record.
pub const ANIMDATA_RECORD_BYTES: usize = 160;

/// Maximum number of per-frame trigger bytes stored in one record.
pub const ANIMDATA_MAX_TRIGGERS: usize = 144;

/// Parsed animation timing and per-frame event metadata for a single COF key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimDataRecord {
    pub frames_per_dir: u32,
    pub animation_speed: i32,
    pub trigger_flags: [u8; ANIMDATA_MAX_TRIGGERS],
}

impl AnimDataRecord {
    /// Returns playback speed in frames per second (`256` = 25 fps, `<= 0` = 0.0).
    #[inline]
    pub fn fps(&self) -> f32 {
        if self.animation_speed <= 0 {
            0.0
        } else {
            25.0 * (self.animation_speed as f32) / 256.0
        }
    }

    /// Returns the event trigger flag at `frame`, or `0` if out of range (`>= 144`).
    #[inline]
    pub fn trigger_at(&self, frame: u32) -> u8 {
        usize::try_from(frame)
            .ok()
            .and_then(|idx| self.trigger_flags.get(idx))
            .copied()
            .unwrap_or(0)
    }

    /// Returns the first frame index `< frames_per_dir.min(144)` with a non-zero trigger flag.
    #[inline]
    pub fn first_trigger_frame(&self) -> Option<u32> {
        let limit = (self.frames_per_dir as usize).min(ANIMDATA_MAX_TRIGGERS);
        self.trigger_flags[..limit]
            .iter()
            .position(|&flag| flag != 0)
            .map(|idx| idx as u32)
    }
}

/// Lookup table of parsed `data/global/animdata.d2` records keyed by uppercase COF token.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnimData {
    records: HashMap<String, AnimDataRecord>,
}

impl AnimData {
    /// Computes the classic 8-bit wrapping byte-sum hash bucket for an ASCII COF name.
    #[inline]
    pub fn hash_name(name: &str) -> u8 {
        name.bytes()
            .fold(0u8, |acc, b| acc.wrapping_add(b.to_ascii_uppercase()))
    }

    /// Parses a binary `data/global/animdata.d2` buffer into a COF lookup map.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut offset = 0usize;
        let mut records = HashMap::new();

        for bucket in 0..ANIMDATA_BUCKETS {
            let raw_count = read_i32_le(bytes, offset)?;
            offset += 4;
            if raw_count < 0 {
                return Err(LegacyError::CorruptPayload {
                    format: "animdata.d2",
                    detail: format!("bucket {bucket} has negative record count {raw_count}"),
                });
            }
            let count = raw_count as usize;
            let bucket_bytes =
                count
                    .checked_mul(ANIMDATA_RECORD_BYTES)
                    .ok_or_else(|| LegacyError::CorruptPayload {
                        format: "animdata.d2",
                        detail: format!("bucket {bucket} record count {count} overflows size"),
                    })?;
            let bucket_end =
                offset
                    .checked_add(bucket_bytes)
                    .ok_or_else(|| LegacyError::CorruptPayload {
                        format: "animdata.d2",
                        detail: format!("bucket {bucket} byte span overflow"),
                    })?;
            if bucket_end > bytes.len() {
                return Err(LegacyError::Truncated {
                    offset,
                    expected: bucket_end,
                    actual: bytes.len(),
                });
            }

            for _ in 0..count {
                let rec = &bytes[offset..offset + ANIMDATA_RECORD_BYTES];
                let name_end = rec[..8].iter().position(|&b| b == 0).unwrap_or(8);
                let name = std::str::from_utf8(&rec[..name_end])
                    .map_err(|err| LegacyError::CorruptPayload {
                        format: "animdata.d2",
                        detail: format!("bucket {bucket} invalid record name: {err}"),
                    })?
                    .to_ascii_uppercase();
                let frames_per_dir = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
                let animation_speed = i32::from_le_bytes([rec[12], rec[13], rec[14], rec[15]]);
                let mut trigger_flags = [0u8; ANIMDATA_MAX_TRIGGERS];
                trigger_flags.copy_from_slice(&rec[16..160]);
                records.insert(
                    name,
                    AnimDataRecord {
                        frames_per_dir,
                        animation_speed,
                        trigger_flags,
                    },
                );
                offset += ANIMDATA_RECORD_BYTES;
            }
        }

        if offset != bytes.len() {
            return Err(LegacyError::CorruptPayload {
                format: "animdata.d2",
                detail: format!(
                    "{} trailing bytes after {} buckets",
                    bytes.len() - offset,
                    ANIMDATA_BUCKETS
                ),
            });
        }

        Ok(Self { records })
    }

    /// Reads and parses `data/global/animdata.d2` through `GameFiles`.
    pub fn load(files: &GameFiles) -> Result<Self> {
        let bytes = files
            .read(ANIMDATA_PATH)
            .map_err(|err| LegacyError::AssetLoad {
                path: ANIMDATA_PATH.to_string(),
                detail: err.0,
            })?;
        Self::parse(&bytes)
    }

    /// Looks up a record by COF token (ASCII case-insensitive, optional `.cof` suffix stripped).
    pub fn get(&self, cof_name: &str) -> Option<&AnimDataRecord> {
        let trimmed = match cof_name.as_bytes().get(cof_name.len().saturating_sub(4)..) {
            Some(tail) if tail.len() == 4 && tail.eq_ignore_ascii_case(b".cof") => {
                &cof_name[..cof_name.len() - 4]
            }
            _ => cof_name,
        };
        if trimmed.is_ascii() && trimmed.len() <= 16 {
            let mut buf = [0u8; 16];
            for (dst, &src) in buf.iter_mut().zip(trimmed.as_bytes()) {
                *dst = src.to_ascii_uppercase();
            }
            let key = std::str::from_utf8(&buf[..trimmed.len()]).ok()?;
            self.records.get(key)
        } else {
            self.records.get(&trimmed.to_ascii_uppercase())
        }
    }

    /// Returns the number of parsed records.
    #[inline]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Returns `true` when no animation records were parsed.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_animdata(entries: &[(&str, u32, i32, &[(usize, u8)])]) -> Vec<u8> {
        let mut buckets: Vec<Vec<[u8; ANIMDATA_RECORD_BYTES]>> = vec![Vec::new(); ANIMDATA_BUCKETS];
        for &(name, frames, speed, triggers) in entries {
            let mut rec = [0u8; ANIMDATA_RECORD_BYTES];
            let raw = name.as_bytes();
            let copy_len = raw.len().min(8);
            rec[..copy_len].copy_from_slice(&raw[..copy_len]);
            rec[8..12].copy_from_slice(&frames.to_le_bytes());
            rec[12..16].copy_from_slice(&speed.to_le_bytes());
            for &(frame, flag) in triggers {
                rec[16 + frame] = flag;
            }
            let bucket = AnimData::hash_name(&name[..copy_len]) as usize;
            buckets[bucket].push(rec);
        }

        let mut out = Vec::new();
        for bucket in buckets {
            out.extend_from_slice(&(bucket.len() as u32).to_le_bytes());
            for rec in bucket {
                out.extend_from_slice(&rec);
            }
        }
        out
    }

    #[test]
    fn parses_multi_bucket_animdata_and_lookup_variants() {
        let bytes = encode_animdata(&[
            ("AMA1HTH", 16, 256, &[(6, 1), (10, 2)]),
            ("SOscSTF", 14, 192, &[(8, 3)]),
            ("BAWL1HS", 8, 384, &[]),
        ]);

        let anim = AnimData::parse(&bytes).expect("valid animdata");
        assert_eq!(anim.len(), 3);
        assert!(!anim.is_empty());

        let am = anim.get("AMA1HTH").expect("exact uppercase match");
        assert_eq!(anim.get("ama1hth"), Some(am));
        assert_eq!(anim.get("ama1hth.cof"), Some(am));
        assert_eq!(anim.get("AMA1HTH.COF"), Some(am));
        assert_eq!(anim.get("AmA1hTh.Cof"), Some(am));
        assert_eq!(am.frames_per_dir, 16);
        assert_eq!(am.animation_speed, 256);
        assert_eq!(am.trigger_at(6), 1);
        assert_eq!(am.trigger_at(10), 2);
        assert_eq!(am.trigger_at(0), 0);
        assert_eq!(am.trigger_at(144), 0);
        assert_eq!(am.trigger_at(u32::MAX), 0);
        assert_eq!(am.first_trigger_frame(), Some(6));

        let sorc = anim.get("soscstf.cof").expect("mixed-case stored record");
        assert_eq!(sorc.frames_per_dir, 14);
        assert_eq!(sorc.animation_speed, 192);
        assert_eq!(sorc.trigger_at(8), 3);
        assert_eq!(sorc.first_trigger_frame(), Some(8));

        let barb = anim.get("BAWL1HS").expect("walk record");
        assert_eq!(barb.first_trigger_frame(), None);
        assert!(anim.get("MISSING").is_none());
    }

    #[test]
    fn fps_and_first_trigger_bounds() {
        let mut flags = [0u8; ANIMDATA_MAX_TRIGGERS];
        flags[12] = 2;
        let rec = AnimDataRecord {
            frames_per_dir: 10,
            animation_speed: 256,
            trigger_flags: flags,
        };
        assert!((rec.fps() - 25.0).abs() < 1e-6);
        assert_eq!(rec.trigger_at(12), 2);
        assert_eq!(rec.first_trigger_frame(), None);

        let fast = AnimDataRecord {
            frames_per_dir: 200,
            animation_speed: 128,
            trigger_flags: {
                let mut f = [0u8; ANIMDATA_MAX_TRIGGERS];
                f[143] = 1;
                f
            },
        };
        assert!((fast.fps() - 12.5).abs() < 1e-6);
        assert_eq!(fast.first_trigger_frame(), Some(143));

        let zero_speed = AnimDataRecord {
            frames_per_dir: 8,
            animation_speed: 0,
            trigger_flags: [0u8; ANIMDATA_MAX_TRIGGERS],
        };
        assert_eq!(zero_speed.fps(), 0.0);

        let neg_speed = AnimDataRecord {
            frames_per_dir: 8,
            animation_speed: -64,
            trigger_flags: [0u8; ANIMDATA_MAX_TRIGGERS],
        };
        assert_eq!(neg_speed.fps(), 0.0);
    }

    #[test]
    fn empty_table_parses_cleanly() {
        let bytes = encode_animdata(&[]);
        assert_eq!(bytes.len(), ANIMDATA_BUCKETS * 4);
        let anim = AnimData::parse(&bytes).expect("empty animdata");
        assert!(anim.is_empty());
        assert_eq!(anim.len(), 0);
    }

    #[test]
    fn rejects_truncated_and_corrupt_inputs() {
        assert!(matches!(
            AnimData::parse(&[]),
            Err(LegacyError::Truncated { .. })
        ));
        assert!(matches!(
            AnimData::parse(&vec![0u8; 255 * 4]),
            Err(LegacyError::Truncated { .. })
        ));

        let mut truncated_record = encode_animdata(&[("AMA1HTH", 16, 256, &[])]);
        truncated_record.truncate(truncated_record.len() - 50);
        assert!(matches!(
            AnimData::parse(&truncated_record),
            Err(LegacyError::Truncated { .. })
        ));

        let mut negative_count = vec![0u8; ANIMDATA_BUCKETS * 4];
        negative_count[0..4].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(matches!(
            AnimData::parse(&negative_count),
            Err(LegacyError::CorruptPayload { .. })
        ));

        let mut trailing = encode_animdata(&[]);
        trailing.push(0);
        assert!(matches!(
            AnimData::parse(&trailing),
            Err(LegacyError::CorruptPayload { .. })
        ));
    }
}
