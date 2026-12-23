//! hitch crowd cut 4: one key-4 palette buffer per unit instead of one per mesh (the same bytes at every entry a
//! draw reads), so a pose change is 2 belt writes per unit instead of 2 per mesh.
//!
//! The original actor VS (`vs_models_v` key 4) reads its bone palette (b2, 512 entries of three float4 rows: 256
//! current, 256 previous) only at the vertex's four raw joint indices (`cb2[3 * joint + 0..2]`, dynamic; no static b2
//! row; read set from the program, wiki "Viewer hitch"). The map host binds the palette rows of the mesh's
//! palette at entries 0..n and n + 256 (`palette_rows`), the rest zero. When every raw joint of every vertex of a
//! mesh is below its palette length n, the shader never reads an entry at or above n. Then the meshes of one unit can
//! share one buffer: mesh k's binding window (24576 bytes) starts at `bases[k]` (256-aligned). The current rows of all
//! meshes lie in [0, extent) and the previous rows in [12288, 12288 + extent). Each mesh reads its own rows at the
//! same window offsets as from its own buffer. A kind with a joint outside its palette, or with more rows than fit
//! below 12288, keeps one buffer per mesh. Off: `D2R_PALETTE_PACK=0`.
use std::sync::atomic::{AtomicU8, Ordering};

/// Byte offset of the previous rows inside a palette window (entry 256).
pub const PREV: usize = crate::map_hair::PREVIOUS_ENTRY * 48;
/// The palette window a draw binds (CB2 size).
pub const WINDOW: usize = crate::map_hair::PALETTE_BYTES;
/// Window base alignment (the WebGPU uniform offset alignment, at most 256).
pub const ALIGN: usize = 256;

static ON: AtomicU8 = AtomicU8::new(0); // 0 unknown, 1 on, 2 off

/// Packing is used unless `D2R_PALETTE_PACK=0`.
pub fn on() -> bool {
    match ON.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::env::var("D2R_PALETTE_PACK").map_or(true, |v| v.trim() != "0");
            ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// loadperf Report 86: multi-bucket key-4 palette packing for multi-mesh actors whose
/// aligned current rows exceed `PREV` (12288 B, e.g., Act II/III town NPCs, hirelings, zombies,
/// rogues, slingers). Off: `D2R_PALETTE_MULTIPACK=0` (legacy 1-buffer-per-mesh fallback).
pub const PALETTE_MULTIPACK_ENV: &str = "D2R_PALETTE_MULTIPACK";

pub fn multipack_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(PALETTE_MULTIPACK_ENV).map_or(true, |v| v.trim() != "0"))
}

/// True when every raw joint index (raw28 bytes 12..16 of each 28-byte row, all four slots whatever their weight) is
/// below `palette_len`.
pub fn joints_within(raw28: &[u8], palette_len: usize) -> bool {
    raw28.len() % 28 == 0 && raw28.chunks_exact(28).all(|r| r[12..16].iter().all(|&j| (j as usize) < palette_len))
}

/// One palette buffer of a unit: the mesh palettes whose rows it holds and their window bases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferPlan {
    pub entries: Vec<(Vec<u32>, usize)>,
    /// End of the current rows (the previous rows start at [`PREV`]).
    pub extent: usize,
    pub size: usize,
}

impl BufferPlan {
    /// The buffer of one mesh alone.
    pub fn single(bones: &[u32]) -> Self {
        let entries = if bones.is_empty() { Vec::new() } else { vec![(bones.to_vec(), 0)] };
        Self { entries, extent: bones.len() * 48, size: WINDOW }
    }

    /// Writes the rows of `pose` into `dst` (`extent` bytes), zero between the meshes.
    pub fn pack(&self, pose: &[[f32; 16]], dst: &mut [u8]) -> crate::Result<()> {
        crate::need(dst.len() == self.extent, "palette destination byte length")?;
        if self.entries.len() > 1 {
            dst.fill(0);
        }
        for (bones, base) in &self.entries {
            write_rows(pose, bones, &mut dst[*base..*base + bones.len() * 48])?;
        }
        Ok(())
    }
}

/// One mesh palette's rows in the [`crate::map_hair::palette_rows`] layout.
fn write_rows(pose: &[[f32; 16]], bones: &[u32], dst: &mut [u8]) -> crate::Result<()> {
    crate::need(bones.len() <= crate::map_hair::PREVIOUS_ENTRY, "mesh palette fits 256 entries")?;
    for (&bone, row) in bones.iter().zip(dst.chunks_exact_mut(48)) {
        let m = pose.get(bone as usize).ok_or_else(|| crate::Error::Invalid("palette bone outside the pose".into()))?;
        let mut finite = true;
        for (i, out) in row.chunks_exact_mut(4).enumerate() {
            let v = m[(i % 4) * 4 + i / 4];
            finite &= v.is_finite();
            out.copy_from_slice(&v.to_le_bytes());
        }
        crate::need(finite, "finite skin matrix")?;
    }
    Ok(())
}

/// The packed layout of one unit's mesh palettes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    /// Window base of each mesh (multiples of [`ALIGN`]).
    pub bases: Vec<usize>,
    /// End of the current rows of the last mesh (the previous rows end at `PREV + extent`).
    pub extent: usize,
    /// Buffer size (the last window's end).
    pub size: usize,
}

/// The layout for meshes with these palette lengths (entries), or None when there is at most one mesh or the rows do
/// not fit below [`PREV`].
pub fn layout(lens: &[usize]) -> Option<Pack> {
    if lens.len() < 2 {
        return None;
    }
    let mut bases = Vec::with_capacity(lens.len());
    let mut at = 0usize;
    for &n in lens {
        bases.push(at);
        at = (at + n * 48).div_ceil(ALIGN) * ALIGN;
    }
    let last = *bases.last()?;
    let extent = last + lens.last()? * 48;
    (extent <= PREV).then_some(Pack { size: last + WINDOW, extent, bases })
}

impl Pack {
    /// The current-rows region [0, extent): each mesh's rows at its base, zero between.
    pub fn current<'a>(&self, rows: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
        let mut out = vec![0u8; self.extent];
        for (r, &b) in rows.into_iter().zip(&self.bases) {
            out[b..b + r.len()].copy_from_slice(r);
        }
        out
    }
    /// The whole buffer at bind: the current region at 0 and again at [`PREV`] (previous = current), zero elsewhere.
    pub fn initial<'a>(&self, rows: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
        let c = self.current(rows);
        let mut out = vec![0u8; self.size];
        out[..c.len()].copy_from_slice(&c);
        out[PREV..PREV + c.len()].copy_from_slice(&c);
        out
    }
}

/// loadperf Report 86: one packed buffer bucket holding a subset of meshes whose aligned
/// current rows all fit within `[0, PREV]` (`<= 12288` B).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackBucket {
    /// `(mesh_index, aligned_base_offset)` in ascending offset order.
    pub meshes: Vec<(usize, usize)>,
    /// End of the current rows of the last mesh in this bucket (`<= PREV`).
    pub extent: usize,
    /// Total buffer size (`last_base + WINDOW`).
    pub size: usize,
}

/// loadperf Report 86: multi-bucket packed palette layout for actors with `> 12288` B of
/// aligned palette rows. Strictly fewer buffers than per-mesh (`buckets.len() < mesh_slot.len()`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiPack {
    pub buckets: Vec<PackBucket>,
    /// For each mesh `k`: `(bucket_index, aligned_base_offset)`.
    pub mesh_slot: Vec<(usize, usize)>,
}

/// First-fit multi-bucket layout for meshes whose rows exceed a single [`PREV`] bucket.
pub fn layout_multi(lens: &[usize]) -> Option<MultiPack> {
    if lens.len() < 2 {
        return None;
    }
    let mut buckets: Vec<PackBucket> = Vec::new();
    let mut next_at: Vec<usize> = Vec::new();
    let mut mesh_slot = vec![(0usize, 0usize); lens.len()];
    for (mi, &n) in lens.iter().enumerate() {
        let bytes = n * 48;
        if bytes > PREV {
            return None;
        }
        let mut placed = None;
        for (bi, at) in next_at.iter_mut().enumerate() {
            let base = *at;
            if base + bytes <= PREV {
                buckets[bi].meshes.push((mi, base));
                buckets[bi].extent = base + bytes;
                buckets[bi].size = base + WINDOW;
                *at = (base + bytes).div_ceil(ALIGN) * ALIGN;
                placed = Some((bi, base));
                break;
            }
        }
        if let Some(slot) = placed {
            mesh_slot[mi] = slot;
        } else {
            let bi = buckets.len();
            buckets.push(PackBucket {
                meshes: vec![(mi, 0)],
                extent: bytes,
                size: WINDOW,
            });
            next_at.push(bytes.div_ceil(ALIGN) * ALIGN);
            mesh_slot[mi] = (bi, 0);
        }
    }
    (buckets.len() < lens.len()).then_some(MultiPack { buckets, mesh_slot })
}

/// `906 PALETTE PACK ...`: once per kind, whether its units pack their palettes and why not.
pub fn line(entity: &str, lens: &[usize], joints_within: bool, pack: Option<&Pack>) -> String {
    let state = match (pack, joints_within) {
        (Some(p), _) => format!("packed: one {} byte buffer per unit, current rows end at {}", p.size, p.extent),
        (None, false) => "per mesh: a raw joint lies outside its mesh palette".into(),
        (None, true) if lens.len() < 2 => "per mesh: one mesh".into(),
        (None, true) => "per mesh: the rows do not fit below 12288".into(),
    };
    format!("906 PALETTE PACK {entity}: {} meshes, palette entries {lens:?}; {state}{}", lens.len(), if on() { "" } else { " (D2R_PALETTE_PACK=0: per mesh)" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every entry a mesh's draw can read (joint j < n: current at j, previous at j + 256) holds the same bytes in its
    /// packed window as in its own per-mesh buffer (as `bind_unit` fills it), at bind and after a pose write of
    /// the current region at 0 and at PREV.
    #[test]
    fn packed_windows_equal_per_mesh_buffers() {
        for lens in [vec![3usize, 70, 1, 64], vec![200, 40], vec![17, 17, 17, 17, 17, 17, 17, 17, 17], vec![2, 200]] {
            let Some(p) = layout(&lens) else { panic!("{lens:?} fits") };
            assert!(p.bases.iter().all(|b| b % ALIGN == 0) && p.extent <= PREV);
            for pose in 0..2u8 {
                let rows: Vec<Vec<u8>> = lens.iter().enumerate()
                    .map(|(mesh, &bones)| {
                        let tag = (mesh as u8).wrapping_mul(37) ^ pose;
                        (0..bones * 48).map(|byte| byte as u8 ^ tag).collect()
                    })
                    .collect();
                let buf = if pose == 0 {
                    p.initial(rows.iter().map(|r| &r[..]))
                } else {
                    let mut b = p.initial(std::iter::repeat_n(&[][..], 0));
                    let c = p.current(rows.iter().map(|r| &r[..]));
                    b[..c.len()].copy_from_slice(&c);
                    b[PREV..PREV + c.len()].copy_from_slice(&c);
                    b
                };
                for (k, &n) in lens.iter().enumerate() {
                    let mut own = vec![0u8; WINDOW];
                    own[..n * 48].copy_from_slice(&rows[k]);
                    own[PREV..PREV + n * 48].copy_from_slice(&rows[k]);
                    let w = &buf[p.bases[k]..p.bases[k] + WINDOW];
                    for j in 0..n {
                        assert_eq!(w[j * 48..j * 48 + 48], own[j * 48..j * 48 + 48], "{lens:?} mesh {k} current {j}");
                        assert_eq!(w[PREV + j * 48..PREV + j * 48 + 48], own[PREV + j * 48..PREV + j * 48 + 48], "{lens:?} mesh {k} previous {j}");
                    }
                }
            }
        }
        assert!(layout(&[200, 100]).is_none() && layout(&[255, 1]).is_none(), "rows beyond 12288 (after alignment) keep one buffer per mesh");
        assert!(layout(&[40]).is_none(), "one mesh: nothing to pack");
    }

    /// The joint check reads all four slots of every row.
    #[test]
    fn joints_within_checks_every_slot() {
        let mut raw = vec![0u8; 28 * 3];
        raw[28 + 12..28 + 16].copy_from_slice(&[0, 1, 2, 3]);
        assert!(joints_within(&raw, 4));
        raw[2 * 28 + 15] = 4; // a fourth slot (whatever its weight) at the palette length
        assert!(!joints_within(&raw, 4));
        assert!(!joints_within(&raw[..27], 4));
    }

    /// loadperf Report 86: multi-bucket packing covers actors exceeding 12288 B (act2hire,
    /// act2guard2, act2female) with exact byte parity in every mesh's CB2 window.
    #[test]
    fn multipack_equals_per_mesh_buffers() {
        let cases = [
            vec![9usize, 5, 14, 38, 4, 4, 7, 2, 34, 7, 103, 1, 44, 28, 2, 2], // act2hire (16 meshes)
            vec![82, 9, 30, 44, 82, 9, 30, 44], // act2guard2 (8 meshes)
            vec![59, 59, 59, 59, 3, 4, 15, 18, 21, 12, 11, 2, 43, 1, 1, 1], // act2male (16 meshes)
        ];
        for lens in cases {
            assert!(layout(&lens).is_none(), "{lens:?} overflows single bucket");
            let mp = layout_multi(&lens).expect("multi-bucket layout fits");
            assert!(mp.buckets.len() <= 2, "{lens:?} should fit in <= 2 buckets, got {}", mp.buckets.len());
            let rows: Vec<Vec<u8>> = lens.iter().enumerate()
                .map(|(m, &bones)| (0..bones * 48).map(|b| (b as u8).wrapping_add((m as u8).wrapping_mul(19))).collect())
                .collect();
            let bufs: Vec<Vec<u8>> = mp.buckets.iter().map(|bk| {
                assert!(bk.extent <= PREV);
                let mut cur = vec![0u8; bk.extent];
                for &(mi, base) in &bk.meshes {
                    assert_eq!(base % ALIGN, 0);
                    cur[base..base + rows[mi].len()].copy_from_slice(&rows[mi]);
                }
                let mut full = vec![0u8; bk.size];
                full[..bk.extent].copy_from_slice(&cur);
                full[PREV..PREV + bk.extent].copy_from_slice(&cur);
                full
            }).collect();
            for (mi, &n) in lens.iter().enumerate() {
                let (bi, base) = mp.mesh_slot[mi];
                let w = &bufs[bi][base..base + WINDOW];
                assert_eq!(&w[..n * 48], &rows[mi][..], "mesh {mi} current");
                assert_eq!(&w[PREV..PREV + n * 48], &rows[mi][..], "mesh {mi} previous");
            }
        }
    }
}
