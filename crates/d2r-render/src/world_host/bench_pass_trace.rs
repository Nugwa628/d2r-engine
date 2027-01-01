//! Headless frame-bench only. Copies at existing pass boundaries, in command
//! order, including unchanged targets when optional draws did not run. No
//! pass breaks, extra submits or render-thread map waits. The bench clears
//! fixed dt after measurement and forgets the host, so drain explicitly there.
use crate::map_display::Plane;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[path = "bench_grass_trace.rs"]
mod grass;

const ENV: &str = "D2R_BENCH_PASS_TRACE";
const FRAMES: &str = "D2R_BENCH_PASS_FRAMES";
const DEFAULT: &str = "397,398,399,400,488,489,490,491";
const MAX_HOSTS: usize = 16;
const MAX_PENDING: u64 = 2 << 30;
const TIMEOUT: Duration = Duration::from_secs(60);

fn selection(spec: &str) -> Option<BTreeSet<u64>> {
    let mut hosts = BTreeSet::new();
    for token in spec.split(',') {
        let host = token.trim().parse::<u64>().ok()?;
        if host == 0 || !hosts.insert(host) || hosts.len() > MAX_HOSTS {
            return None;
        }
    }
    Some(hosts)
}

pub(super) struct Trace {
    hosts: BTreeSet<u64>,
    grass_only: bool,
    pending: Arc<AtomicU64>,
    tx: mpsc::Sender<Batch>,
    worker: thread::JoinHandle<()>,
}

impl Trace {
    pub(super) fn open() -> Option<Box<Self>> {
        let path = std::env::var_os(ENV)?;
        if path.is_empty()
            || std::env::args_os().nth(1).as_deref() != Some(OsStr::new("frame-bench"))
        {
            return None;
        }
        let grass_only =
            std::env::var_os("D2R_BENCH_GRASS").as_deref() == Some(OsStr::new("1"));
        let default = if grass_only { grass::DEFAULT } else { DEFAULT };
        let spec = std::env::var_os(FRAMES);
        let Some(hosts) = selection(
            &spec
                .as_deref()
                .unwrap_or(OsStr::new(default))
                .to_string_lossy(),
        ) else {
            eprintln!("{FRAMES} needs 1..={MAX_HOSTS} distinct positive comma-separated host IDs");
            return None;
        };
        let file = File::create(&path)
            .map_err(|e| eprintln!("{ENV} cannot create {path:?}: {e}"))
            .ok()?;
        let (tx, rx) = mpsc::channel::<Batch>();
        let worker = thread::Builder::new()
            .name("bench pass hashes".into())
            .spawn(move || {
                let mut out = BufWriter::new(file);
                for batch in rx {
                    let row = batch.collect();
                    if let Err(e) = writeln!(out, "{row}").and_then(|_| out.flush()) {
                        eprintln!("{ENV} cannot write {path:?}: {e}");
                        break;
                    }
                }
            })
            .map_err(|e| eprintln!("{ENV} cannot start collector: {e}"))
            .ok()?;
        Some(Box::new(Self {
            hosts,
            grass_only,
            pending: Arc::default(),
            tx,
            worker,
        }))
    }

    pub(super) fn select(&mut self, host: u64, device: &wgpu::Device) -> Option<Box<Frame>> {
        self.hosts.remove(&host).then(|| {
            Box::new(Frame {
                host,
                grass_only: self.grass_only,
                placement: None,
                device: device.clone(),
                pending: self.pending.clone(),
                bytes: 0,
                passes: Vec::new(),
                planes: Vec::new(),
            })
        })
    }

    pub(super) fn submit(&self, frame: Box<Frame>) {
        let (tx, rx) = mpsc::channel();
        let textures = frame.planes.iter().map(|(i, p)| (*i, &p.buffer));
        let placement = frame.placement.iter().map(|p| (p.index, &p.buffer));
        for (index, buffer) in textures.chain(placement) {
            let tx = tx.clone();
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send((index, result));
                });
        }
        let batch = Batch {
            frame,
            rx,
            deadline: Instant::now() + TIMEOUT,
        };
        if self.tx.send(batch).is_err() {
            eprintln!("{ENV} collector closed");
        }
    }

    pub(super) fn finish(self, device: &wgpu::Device) {
        if !self.hosts.is_empty() {
            eprintln!("{ENV} hosts not reached: {:?}", self.hosts);
        }
        drop(self.tx);
        if let Err(e) = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(TIMEOUT),
        }) {
            eprintln!("{ENV} drain: {e}");
        }
        if self.worker.join().is_err() {
            eprintln!("{ENV} collector panicked");
        }
    }
}

pub(super) struct Frame {
    host: u64,
    pub(super) grass_only: bool,
    placement: Option<grass::Placement>,
    device: wgpu::Device,
    pending: Arc<AtomicU64>,
    bytes: u64,
    passes: Vec<Value>,
    planes: Vec<(usize, Plane)>,
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.pending.fetch_sub(self.bytes, Relaxed);
    }
}

impl Frame {
    // Single producer. Only the collector can reduce the outstanding total.
    fn reserve(&mut self, bytes: u64) -> bool {
        if bytes > self.device.limits().max_buffer_size
            || self.pending.load(Relaxed) + bytes > MAX_PENDING
        {
            return false;
        }
        self.pending.fetch_add(bytes, Relaxed);
        self.bytes += bytes;
        true
    }

    pub(super) fn unavailable(&mut self, name: &str, reason: &str) {
        self.passes
            .push(json!({"name": name, "unavailable": reason}));
    }

    pub(super) fn copy(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        name: &str,
        texture: &wgpu::Texture,
    ) {
        let format = texture.format();
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return self.unavailable(name, "no COPY_SRC");
        }
        if texture.sample_count() != 1
            || texture.depth_or_array_layers() != 1
            || format.block_dimensions() != (1, 1)
        {
            return self.unavailable(name, "requires a single uncompressed 2D target");
        }
        let aspect = if format.has_depth_aspect() && format.has_stencil_aspect() {
            Some(wgpu::TextureAspect::DepthOnly)
        } else {
            None
        };
        let Some(bpp) = format.block_copy_size(aspect) else {
            return self.unavailable(name, "format has no direct byte copy");
        };
        let (width, height) = (texture.width(), texture.height());
        let stride = (width * bpp).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let bytes = u64::from(stride) * u64::from(height);
        if !self.reserve(bytes) {
            return self.unavailable(name, "readback budget exceeded");
        }
        let plane = Plane::copy(&self.device, encoder, name, texture, bpp);
        self.planes.push((self.passes.len(), plane));
        self.passes.push(json!({"name": name, "format": format!("{format:?}"), "width": width, "height": height}));
    }
}

struct Batch {
    frame: Box<Frame>,
    rx: mpsc::Receiver<Completion>,
    deadline: Instant,
}

type Completion = (usize, Result<(), wgpu::BufferAsyncError>);

// Map callbacks can arrive out of order. Holes include unavailable targets
// without a callback. Never give a failed or missing map an empty digest.
fn completions(rx: &mpsc::Receiver<Completion>, count: usize, deadline: Instant) -> Vec<bool> {
    let mut mapped = vec![false; count];
    while let Ok((index, result)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        mapped[index] = result.is_ok();
    }
    mapped
}

impl Batch {
    fn collect(mut self) -> Value {
        let frame = &mut *self.frame;
        let mapped = completions(&self.rx, frame.passes.len(), self.deadline);
        // Join the visibility targets to the live records before unmapping any plane.
        if let Some(p) = &frame.placement {
            p.collect(&mut frame.passes[p.index], &mapped, &frame.planes);
        }
        for (index, plane) in &frame.planes {
            let row = &mut frame.passes[*index];
            if !mapped[*index] {
                row["unavailable"] = json!("map failed or timed out");
                continue;
            }
            let slice = plane.buffer.slice(..);
            match slice.get_mapped_range() {
                Ok(bytes) => {
                    let width = (plane.width * plane.bytes_per_texel) as usize;
                    row["sha256"] = json!(digest(&bytes, width, plane.padded_row as usize));
                }
                Err(e) => row["unavailable"] = json!(format!("map range: {e}")),
            }
            plane.buffer.unmap();
        }
        json!({"host": frame.host, "passes": frame.passes})
    }
}

fn digest(data: &[u8], row: usize, stride: usize) -> String {
    let mut sha = Sha256::new();
    for bytes in data.chunks_exact(stride) {
        sha.update(&bytes[..row]);
    }
    format!("{:x}", sha.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_host_selector_is_one_based_and_consumed_once() {
        let mut hosts = selection(DEFAULT).unwrap();
        assert_eq!(hosts.len(), 8);
        assert!(hosts.remove(&491));
        assert!(!hosts.remove(&491));
        assert!(selection(" 1, 2 ").is_some());
        for bad in [
            "",
            "0",
            "1,",
            "1,1",
            "-1",
            "3-7",
            "1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17",
        ] {
            assert!(selection(bad).is_none());
        }
    }

    #[test]
    fn out_of_order_maps_leave_unavailable_failed_and_missing_slots_empty() {
        let (tx, rx) = mpsc::channel();
        tx.send((3, Ok(()))).unwrap();
        tx.send((2, Err(wgpu::BufferAsyncError))).unwrap();
        tx.send((0, Ok(()))).unwrap();
        drop(tx);
        assert_eq!(
            completions(&rx, 5, Instant::now() + TIMEOUT),
            [true, false, false, true, false]
        );
    }

    #[test]
    fn full_rows_in_order_exclude_only_padding() {
        let expected = d2r_shader::sha256(b"abcdef");
        assert_eq!(digest(b"abc0def1", 3, 4), expected);
        assert_eq!(digest(b"abc2def3", 3, 4), expected);
        assert_eq!(digest(b"abcdef", 3, 3), expected);
        assert_ne!(digest(b"abc0deg1", 3, 4), expected);
        assert_ne!(digest(b"def1abc0", 3, 4), expected);
    }
}
