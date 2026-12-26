//! draws cut 11: per-frame buffer uploads through one staging belt.
//!
//! wgpu-core's `Queue::write_buffer` creates and maps a new staging buffer for every call and takes
//! the pending-writes lock. The monster stage makes about 18 such calls per cow and frame (6 posed
//! vertex buffers, root16, 6 fur roots, ps6, 2 palettes, fur ps2). Here the same bytes go into
//! sub-allocations of reused, persistently mapped chunks (`wgpu::util::StagingBelt`), and one
//! command buffer of `copy_buffer_to_buffer` is submitted at the end of the stage.
//!
//! Ordering: a `queue.write_buffer` lands before the commands of the next submit; the belt's copy
//! command buffer is submitted at the end of the stage, which is before the frame's own command
//! buffers and after every earlier submit, so every GPU read sees the same bytes. Each staged
//! buffer is written once per frame. Same bytes, same destinations; only the transport changes.
//!
//! `D2R_UPLOAD=0` turns it off (every write goes to `queue.write_buffer` as before).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Chunk size of the belt (larger writes get a chunk of their own size).
pub const CHUNK: u64 = 4 << 20;

/// Uploads made through the belt (writes, bytes) since start.
pub static WRITES: AtomicU64 = AtomicU64::new(0);
pub static BYTES: AtomicU64 = AtomicU64::new(0);

/// Off switch: `D2R_UPLOAD=0`.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UPLOAD").map(|v| v.trim() != "0").unwrap_or(true))
}

/// A buffer write sink: the queue (former path) or this frame's open belt.
pub trait Write {
    /// `data` to `buf` at `offset`; offset and length multiples of 4 (as `Queue::write_buffer`).
    fn write(&mut self, buf: &wgpu::Buffer, offset: u64, data: &[u8]);
}

/// The former path: `queue.write_buffer`.
pub struct Queued<'a>(pub &'a wgpu::Queue);

impl Write for Queued<'_> {
    fn write(&mut self, buf: &wgpu::Buffer, offset: u64, data: &[u8]) {
        self.0.write_buffer(buf, offset, data);
    }
}

/// The persistent belt (kept by its owner across frames).
pub struct Belt {
    belt: wgpu::util::StagingBelt,
}

impl Belt {
    pub fn new(device: &wgpu::Device) -> Self {
        Self { belt: wgpu::util::StagingBelt::new(device.clone(), CHUNK) }
    }
    /// Belt space to fill off the frame thread for [`Writer::copy`]; fill or drop it before the belt is finished.
    pub fn reserve(&mut self, size: u64) -> Option<Reserved> {
        let size = wgpu::BufferSize::new(size)?;
        let slice = self.belt.allocate(size, const { wgpu::BufferSize::new(wgpu::COPY_BUFFER_ALIGNMENT).unwrap() });
        let region = Region { buffer: slice.buffer().clone(), offset: slice.offset() };
        slice.get_mapped_range_mut().ok().map(|view| Reserved { view, region })
    }
    /// Return the closed chunks (harmless when none is closed).
    pub fn recall(&mut self) {
        self.belt.recall();
    }
}

/// Mapped belt space not filled yet ([`Belt::reserve`]).
pub struct Reserved {
    view: wgpu::BufferViewMut,
    region: Region,
}

impl Reserved {
    /// Writes `bytes` (at most the reserved size) at the start of the space.
    pub fn fill(mut self, bytes: &[u8]) -> Region {
        self.view.slice(..bytes.len()).copy_from_slice(bytes);
        self.region
    }
}

/// Filled belt space, the source of [`Writer::copy`].
pub struct Region {
    buffer: wgpu::Buffer,
    offset: u64,
}

/// One stage's writer: the open belt with its copy encoder, or the queue when off.
pub enum Writer<'a> {
    Queue(&'a wgpu::Queue),
    Belt { belt: &'a mut Belt, encoder: wgpu::CommandEncoder, writes: u64, bytes: u64 },
}

impl<'a> Writer<'a> {
    /// Records the copy of `bytes` of `from` to `buf` at `offset` (lengths and offsets multiples of 4).
    pub fn copy(&mut self, buf: &wgpu::Buffer, offset: u64, from: &Region, bytes: std::ops::Range<usize>) {
        crate::crowd::WRITE_CALLS.fetch_add(1, Ordering::Relaxed); // Crowd split write count (timing only)
        let Writer::Belt { encoder, writes, bytes: total, .. } = self else { unreachable!("belt space is reserved only while the belt is on") };
        encoder.copy_buffer_to_buffer(&from.buffer, from.offset + bytes.start as u64, buf, offset, bytes.len() as u64);
        *writes += 1;
        *total += bytes.len() as u64;
    }
    /// The belt writer when on (creating the belt in `slot` once), else the queue.
    pub fn open(slot: &'a mut Option<Belt>, device: &wgpu::Device, queue: &'a wgpu::Queue) -> Self {
        if !on() {
            return Writer::Queue(queue);
        }
        let belt = slot.get_or_insert_with(|| Belt::new(device));
        let encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("upload") });
        Writer::Belt { belt, encoder, writes: 0, bytes: 0 }
    }

    /// Submit the copies (nothing when no write was made) and return the chunks to the belt once
    /// the GPU has read them.
    pub fn finish(self, queue: &wgpu::Queue) {
        if let Writer::Belt { belt, encoder, writes, bytes } = self {
            belt.belt.finish();
            if writes > 0 {
                queue.submit([encoder.finish()]);
                WRITES.fetch_add(writes, Ordering::Relaxed);
                BYTES.fetch_add(bytes, Ordering::Relaxed);
            }
            belt.belt.recall();
        }
    }

    /// As [`Self::finish`] without the submit: the chunks are closed and the copy
    /// encoder is returned (None when no write was made, or when off) for the caller to submit before every reader;
    /// the chunks come back by themselves after that submit.
    pub fn finish_deferred(self) -> Option<wgpu::CommandEncoder> {
        match self {
            Writer::Belt { belt, encoder, writes, bytes } => {
                if writes > 0 {
                    belt.belt.finish_and_recall_on_submit(&encoder);
                } else {
                    belt.belt.finish();
                    belt.belt.recall();
                }
                (writes > 0).then(|| {
                    WRITES.fetch_add(writes, Ordering::Relaxed);
                    BYTES.fetch_add(bytes, Ordering::Relaxed);
                    encoder
                })
            }
            Writer::Queue(_) => None,
        }
    }
}

impl Write for Writer<'_> {
    fn write(&mut self, buf: &wgpu::Buffer, offset: u64, data: &[u8]) {
        crate::crowd::WRITE_CALLS.fetch_add(1, Ordering::Relaxed); // Crowd split write count (timing only)
        match self {
            Writer::Queue(q) => q.write_buffer(buf, offset, data),
            Writer::Belt { belt, encoder, writes, bytes } => {
                let Some(size) = wgpu::BufferSize::new(data.len() as u64) else { return };
                let mut view = belt.belt.write_buffer(encoder, buf, offset, size);
                view.copy_from_slice(data);
                *writes += 1;
                *bytes += data.len() as u64;
            }
        }
    }
}

/// `906 UPLOAD ...` summary line.
pub fn line() -> String {
    format!(
        "906 UPLOAD belt writes {} bytes {} ({})",
        WRITES.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
        if on() { "on" } else { "off: D2R_UPLOAD=0" }
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_names_the_switch() {
        assert!(super::line().starts_with("906 UPLOAD belt writes "));
    }
}
