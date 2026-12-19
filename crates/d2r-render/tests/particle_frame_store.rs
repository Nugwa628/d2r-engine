//! The frame store shares the record files. Check ownership and every frame using authored
//! in-memory bytes. The ignored package check also measures the full catalogue's live heap.
#![cfg(feature = "map-particles")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};

use d2r_render::map_particles as mp;

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_add(n as isize - l.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

const SAMPLE: usize = 308;

struct Recording(BTreeMap<String, Arc<[u8]>>);

impl mp::pack::Files for Recording {
    fn read(&self, path: &Path) -> std::io::Result<Arc<[u8]>> {
        self.0.get(path.to_str().unwrap()).cloned().ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }

    fn list(&self, dir: &Path) -> std::io::Result<Vec<String>> {
        assert_eq!(dir, Path::new(""));
        Ok(self.0.keys().cloned().collect())
    }
}

fn recording() -> Recording {
    const FRAMES: usize = 3;
    let mut mesh = b"D2ICE001".to_vec();
    mesh.extend((FRAMES as u32).to_le_bytes());
    mesh.extend(60f32.to_le_bytes());
    // The record parser reads two length-prefixed shader blobs and checks their signatures.
    for blob in [b"DXBCvertex".as_slice(), b"DXBCpixel".as_slice()] {
        mesh.extend((blob.len() as u32).to_le_bytes());
        mesh.extend(blob);
    }
    mesh.extend([0; 112 + 4]);
    mesh.extend((0..FRAMES * SAMPLE).map(|i| i as u8));
    let mut files = BTreeMap::new();
    files.insert("mesh-preview.d12".to_owned(), Arc::from(mesh));
    for (name, header, stride) in mp::PER_FRAME {
        let mut bytes = vec![0; header];
        bytes.extend((0..FRAMES * stride).map(|i| (stride + i) as u8));
        files.insert(name.to_owned(), Arc::from(bytes));
    }
    Recording(files)
}

fn u32_at(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

/// Offset of the first sample in mesh-preview.d12 (D2ICE001: magic, frames, fps, VS blob, PS blob,
/// 112 material bytes, physical u32), parsed independently of `ParticleRecord::load`.
fn sample_offset(b: &[u8]) -> usize {
    let mut at = 16;
    for _ in 0..2 {
        at += 4 + u32_at(b, at);
    }
    at + 112 + 4
}

fn check_frames(k: &str, r: &mp::ParticleRecord) {
    let m = &r.files["mesh-preview.d12"];
    let at = sample_offset(m);
    assert!(r.frames > 0);
    assert_eq!(r.store.frames(), r.frames);
    assert_eq!(m.len(), at + SAMPLE * r.frames, "{k} part {} layout", r.part);
    let mut names = Vec::new();
    for (name, header, stride) in mp::PER_FRAME {
        if let Some(d) = r.files.get(name) {
            assert_eq!(d.len(), header + stride * r.frames);
            names.push(name.to_string());
        }
    }
    names.sort();
    assert_eq!(r.store.sidecar_names(), names, "{k} part {} sidecar set", r.part);
    for f in 0..r.frames {
        let fr = r.store.frame(f).unwrap();
        assert_eq!(&fr.sample[..], &m[at + f * SAMPLE..at + (f + 1) * SAMPLE], "{k} part {} frame {f} sample", r.part);
        assert_eq!(fr.side.len(), names.len());
        for (name, header, stride) in mp::PER_FRAME {
            if let Some(d) = r.files.get(name) {
                assert_eq!(&fr.side[name][..], &d[header + f * stride..header + (f + 1) * stride], "{k} part {} frame {f} {name}", r.part);
            }
        }
    }
    assert!(r.store.frame(r.frames).is_err(), "frame past the recording");
}

#[test]
fn pstore_frames_share_record_bytes() {
    let input = recording();
    let r = mp::ParticleRecord::load_in(&input, 7, false, Path::new("")).unwrap();
    assert_eq!(r.files.len(), input.0.len());
    check_frames("authored", &r);
    for (name, bytes) in &input.0 {
        assert!(Arc::ptr_eq(bytes, &r.files[name]), "{name}: record copied the file");
        assert_eq!(Arc::strong_count(bytes), 3, "{name}: input, record and store share one allocation");
    }
    drop(r.store);
    for (name, bytes) in &input.0 {
        assert_eq!(Arc::strong_count(bytes), 2, "{name}: dropping the store releases its reference");
    }
}

#[test]
fn pstore_rejects_truncated_record_and_sidecar() {
    for name in ["mesh-preview.d12", "atlas.d12"] {
        let mut input = recording();
        let bytes = input.0.get_mut(name).unwrap();
        *bytes = Arc::from(&bytes[..bytes.len() - 1]);
        assert!(mp::ParticleRecord::load_in(&input, 7, false, Path::new("")).is_err(), "{name}");
    }
}

#[test]
#[ignore = "requires recorded particle, orb and skull packages under D2R_WINDOW_FIXTURE_ROOT with D2R_PREPARED=0"]
fn pstore_frames_equal_files_and_no_second_copy() {
    let root = std::env::var_os("D2R_WINDOW_FIXTURE_ROOT").filter(|p| !p.is_empty()).map(PathBuf::from)
        .expect("set D2R_WINDOW_FIXTURE_ROOT to the recorded package root");
    assert_eq!(std::env::var("D2R_PREPARED").as_deref(), Ok("0"), "set D2R_PREPARED=0 to load recorded bundles");
    let mut keys: BTreeSet<String> = mp::BUNDLES.iter().map(|(k, _)| k.to_string()).collect();
    keys.extend(mp::experience_orbs::ORB_BUNDLES.iter().map(|(k, _)| k.to_string()));
    keys.extend(mp::skull::skull_keys().map(str::to_owned));
    let base = LIVE.load(Ordering::Relaxed);
    let cat = mp::Catalogue::load_with(&root, &keys, false)
        .unwrap_or_else(|e| panic!("loading recorded packages under {}: {e}", root.display()));
    let live = LIVE.load(Ordering::Relaxed) - base;
    // The runtime can withhold an unreadable effect while returning a partial catalogue.
    for key in &keys {
        assert!(cat.effects.contains_key(key), "missing recorded effect {key}");
    }
    let (mut recs, mut frames, mut files, mut seen) = (0usize, 0usize, 0usize, HashSet::new());
    for (k, e) in &cat.effects {
        assert!(!e.records.is_empty(), "{k}: no records");
        for r in &e.records {
            recs += 1;
            frames += r.frames;
            check_frames(k, r);
            for f in r.files.values() {
                if seen.insert(f.as_ptr() as usize) {
                    files += f.len();
                }
            }
        }
    }
    assert!(recs > 0 && frames > 0 && files > 0 && live > 0);
    let ratio = live as f64 / files as f64;
    println!(
        "pstore effects {} records {recs} frames {frames}: live heap {:.1} MiB, record files {:.1} MiB, ratio {ratio:.3}",
        cat.effects.len(),
        live as f64 / 1048576.,
        files as f64 / 1048576.
    );
    assert!(ratio < 1.10, "catalogue holds {ratio:.2}x its record files (a second copy of the recorded frames?)");
}
