//! parts B1.1 (memory DESIGN 3b/3c, Stage B1): GPU asset cache by game path.
//!
//! One device copy per original model / texture file, keyed by the catalogue's model key or
//! lower-case texture path, with the lane-933 lease + grace-LRU lifetime
//! ([`d2r_map::asset_cache::AssetCache`]). Route: file -> bounded staging pool -> VRAM. The file
//! is read without the catalogue's caches ([`d2r_map::generation::window_packets::asset_files`]),
//! copied into a staging chunk, and the CPU copy is dropped when the copies are submitted; no
//! decoded copy is kept. A revived lease needs no read; a reload after eviction reads the file
//! again.
//!
//! The staging pool is bounded: at most [`STAGING_CHUNKS`] buffers of [`STAGING_CHUNK`] bytes,
//! all labelled [`STAGING_LABEL`] (counted by that label in the A0 memory line through
//! [`MapAssets::memory`]). A copy larger than the free part of a chunk is split (buffer ranges
//! by bytes, texture mips by block rows). A load waits for a chunk to come back from the GPU
//! when all chunks are in flight.
//!
//! Content key: the CASC content key from the catalogue's storage index
//! ([`SourceCatalog::content_key`], no second MD5); legacy folder roots fall back to an MD5 of
//! the uploaded bytes (labelled in [`AssetFacts::ckey_source`]).
//!
//! Used only by the `assets-check` test binary in B1.1 (no renderer consumer yet).
use bytemuck::cast_slice;
use d2r_map::asset_cache::{AssetCache, Lease, Occupancy, content_key};
use d2r_map::generation::window_packets::SourceCatalog;
use d2r_map::generation::window_packets::asset_files::{ModelFile, TextureRead};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const STAGING_LABEL: &str = "assets-staging";
/// Bytes per staging chunk (a BC3 4096x4096 mip 0 is one chunk).
pub const STAGING_CHUNK: u64 = 16 << 20;
/// Upper bound of staging chunks alive at once (bounded pool: 64 MiB).
pub const STAGING_CHUNKS: usize = 4;
/// Vertex block alignment inside a model's vertex buffer.
pub const VERTEX_ALIGN: u64 = 256;
const ROW_ALIGN: u64 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;
/// Offset alignment of a texture copy in a staging chunk (`D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`): from any
/// other offset, wgpu may first copy the texels to a buffer of their own.
const PLACE_ALIGN: u64 = 512;
const MAP_ALIGN: u64 = wgpu::MAP_ALIGNMENT;
const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct AssetError(pub String);
impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AssetError {}
pub type Result<T> = std::result::Result<T, AssetError>;
fn bad<T>(s: impl Into<String>) -> Result<T> {
    Err(AssetError(s.into()))
}
fn align(v: u64, a: u64) -> u64 {
    v.div_ceil(a) * a
}

/// Where an asset's content key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum CkeySource {
    /// CASC storage index (GameFiles), no hash computed.
    Storage,
    /// MD5 of the uploaded bytes (legacy folder roots).
    Md5Uploaded,
}

/// Load facts of one asset (test output / receipts).
#[derive(Clone, Debug, serde::Serialize)]
pub struct AssetFacts {
    pub path: String,
    pub ckey_source: CkeySource,
    /// Bytes of the source read held on the CPU (accounted: file or imported arrays).
    pub cpu_read_bytes: usize,
    /// Device bytes of the asset.
    pub gpu_bytes: u64,
    /// Staging copies recorded and submits issued for this load.
    pub staging_copies: u32,
    pub submits: u32,
}

/// A vertex block of a model: byte range in [`GpuModel::vertices`].
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct RawRange {
    pub offset: u64,
    pub bytes: u64,
    pub stride: u32,
    pub count: u32,
}

/// A part (draw section) of a model, by catalogue part ordinal.
#[derive(Clone, Debug, serde::Serialize)]
pub struct PartRange {
    pub name: String,
    pub render_layer: u32,
    /// Index into [`GpuModel::raw`].
    pub raw_mesh: u32,
    /// First index in [`GpuModel::indices`] (u32 indices).
    pub first_index: u32,
    pub index_count: u32,
}

/// Device copy of one original model: all vertex blocks in one buffer, all part indices in one.
pub struct GpuModel {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub raw: Vec<Option<RawRange>>,
    pub parts: Vec<PartRange>,
    pub facts: AssetFacts,
}

/// Device copy of one original texture file (every mip).
pub struct GpuTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub dxgi: u32,
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    pub facts: AssetFacts,
}

/// (wgpu format, block edge, bytes per block) of a binding DXGI format (the formats
/// `asset_files::TextureRead::dxgi` yields).
pub fn dxgi_format(dxgi: u32) -> Option<(wgpu::TextureFormat, u32, u32)> {
    match dxgi {
        77 => Some((wgpu::TextureFormat::Bc3RgbaUnorm, 4, 16)),
        78 => Some((wgpu::TextureFormat::Bc3RgbaUnormSrgb, 4, 16)),
        80 => Some((wgpu::TextureFormat::Bc4RUnorm, 4, 8)),
        _ => None,
    }
}

/// Counters of the staging pool.
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct StagingStats {
    pub chunks_created: usize,
    pub chunks_alive: usize,
    pub bytes_alive: u64,
    pub bound_bytes: u64,
    pub submits: u64,
    pub copies: u64,
    pub staged_bytes: u64,
    /// Times a load waited for a chunk to return from the GPU.
    pub waits: u64,
}

/// Bounded pool of mapped staging chunks (`MAP_WRITE | COPY_SRC`).
pub struct StagingPool {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Chunks mapped and ready to write (returned by the map callback after the GPU used them).
    ready: Arc<Mutex<Vec<wgpu::Buffer>>>,
    created: AtomicUsize,
    submits: AtomicU64,
    copies: AtomicU64,
    staged: AtomicU64,
    waits: AtomicU64,
    /// One upload at a time (a load holds the pool while it stages and submits).
    gate: Mutex<()>,
}

impl StagingPool {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self {
            device,
            queue,
            ready: Arc::new(Mutex::new(Vec::new())),
            created: AtomicUsize::new(0),
            submits: AtomicU64::new(0),
            copies: AtomicU64::new(0),
            staged: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            gate: Mutex::new(()),
        }
    }
    pub fn stats(&self) -> StagingStats {
        let n = self.created.load(Ordering::Relaxed);
        StagingStats {
            chunks_created: n,
            chunks_alive: n,
            bytes_alive: n as u64 * STAGING_CHUNK,
            bound_bytes: STAGING_CHUNKS as u64 * STAGING_CHUNK,
            submits: self.submits.load(Ordering::Relaxed),
            copies: self.copies.load(Ordering::Relaxed),
            staged_bytes: self.staged.load(Ordering::Relaxed),
            waits: self.waits.load(Ordering::Relaxed),
        }
    }
    fn acquire(&self) -> Result<wgpu::Buffer> {
        loop {
            if let Some(b) = self.ready.lock().unwrap_or_else(|e| e.into_inner()).pop() {
                return Ok(b);
            }
            if self.created.load(Ordering::Relaxed) < STAGING_CHUNKS {
                self.created.fetch_add(1, Ordering::Relaxed);
                return Ok(self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(STAGING_LABEL),
                    size: STAGING_CHUNK,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                }));
            }
            self.waits.fetch_add(1, Ordering::Relaxed);
            self.device
                .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(WAIT) })
                .map_err(|e| AssetError(format!("{STAGING_LABEL}: waiting for a chunk: {e}")))?;
        }
    }
    fn begin(&self) -> Upload<'_> {
        Upload {
            gate: Some(self.gate.lock().unwrap_or_else(|e| e.into_inner())),
            pool: self,
            encoder: None,
            chunk: None,
            used: 0,
            copies: 0,
            submits: 0,
        }
    }
}

/// One asset's staging session: copies are recorded into the current chunk; a full chunk is
/// submitted and returned to the pool by its map callback once the GPU has read it.
struct Upload<'a> {
    gate: Option<std::sync::MutexGuard<'a, ()>>,
    pool: &'a StagingPool,
    encoder: Option<wgpu::CommandEncoder>,
    chunk: Option<wgpu::Buffer>,
    used: u64,
    copies: u32,
    submits: u32,
}

impl Upload<'_> {
    /// Free bytes of the current chunk at `alignment`, acquiring a chunk when none is open.
    fn room(&mut self, alignment: u64) -> Result<u64> {
        if self.chunk.is_none() {
            self.chunk = Some(self.pool.acquire()?);
            self.used = 0;
        }
        Ok(STAGING_CHUNK.saturating_sub(align(self.used, alignment)))
    }
    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        let d = &self.pool.device;
        self.encoder.get_or_insert_with(|| d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("assets-upload") }))
    }
    /// Write `src` at the aligned cursor of the current chunk; returns the staging offset.
    fn put(&mut self, src: &[u8], alignment: u64) -> Result<u64> {
        let at = align(self.used, alignment);
        let chunk = self.chunk.as_ref().expect("open chunk");
        let mut view = chunk.slice(at..at + src.len() as u64).get_mapped_range_mut().map_err(|e| AssetError(format!("{STAGING_LABEL} mapping: {e}")))?;
        view.copy_from_slice(src);
        drop(view);
        self.used = at + src.len() as u64;
        self.pool.staged.fetch_add(src.len() as u64, Ordering::Relaxed);
        Ok(at)
    }
    /// `src` (length a multiple of 4) to `dst` at `dst_offset`, split over chunks.
    fn buffer(&mut self, dst: &wgpu::Buffer, dst_offset: u64, src: &[u8]) -> Result<()> {
        if src.len() % 4 != 0 || dst_offset % 4 != 0 {
            return bad("buffer copy not 4-byte aligned");
        }
        let mut done = 0usize;
        while done < src.len() {
            // Mapped staging views start at wgpu::MAP_ALIGNMENT (8) offsets; copy sizes stay
            // multiples of 4 (first GPU run: offset 291092 refused).
            let mut room = self.room(MAP_ALIGN)? & !3;
            if room == 0 {
                self.flush()?;
                room = self.room(MAP_ALIGN)? & !3;
            }
            let n = (src.len() - done).min(room as usize);
            let at = self.put(&src[done..done + n], MAP_ALIGN)?;
            let chunk = self.chunk.clone().expect("open chunk");
            self.encoder().copy_buffer_to_buffer(&chunk, at, dst, dst_offset + done as u64, n as u64);
            self.copies += 1;
            self.pool.copies.fetch_add(1, Ordering::Relaxed);
            done += n;
        }
        Ok(())
    }
    /// Mip `mip` of `texture` from tightly packed block rows `data` (`row_bytes` per block row),
    /// split by block rows over chunks (rows padded to the copy pitch in staging).
    fn texture_mip(&mut self, texture: &wgpu::Texture, mip: u32, block: u32, width: u32, row_bytes: u32, data: &[u8]) -> Result<()> {
        let rows = data.len() / row_bytes as usize;
        let pitch = align(row_bytes as u64, ROW_ALIGN);
        if pitch > STAGING_CHUNK {
            return bad("texture row larger than a staging chunk");
        }
        let mut r0 = 0usize;
        while r0 < rows {
            let mut room = self.room(PLACE_ALIGN)?;
            if room < pitch {
                self.flush()?;
                room = self.room(PLACE_ALIGN)?;
            }
            let n = ((room / pitch) as usize).min(rows - r0);
            let at = align(self.used, PLACE_ALIGN);
            let chunk = self.chunk.clone().expect("open chunk");
            {
                let mut view = chunk.slice(at..at + n as u64 * pitch).get_mapped_range_mut().map_err(|e| AssetError(format!("{STAGING_LABEL} mapping: {e}")))?;
                for r in 0..n {
                    let src = &data[(r0 + r) * row_bytes as usize..(r0 + r + 1) * row_bytes as usize];
                    view.slice(r * pitch as usize..r * pitch as usize + row_bytes as usize).copy_from_slice(src);
                }
            }
            self.used = at + n as u64 * pitch;
            self.pool.staged.fetch_add((n * row_bytes as usize) as u64, Ordering::Relaxed);
            self.encoder().copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo { buffer: &chunk, layout: wgpu::TexelCopyBufferLayout { offset: at, bytes_per_row: Some(pitch as u32), rows_per_image: Some(n as u32) } },
                wgpu::TexelCopyTextureInfo { texture, mip_level: mip, origin: wgpu::Origin3d { x: 0, y: r0 as u32 * block, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::Extent3d { width: width.div_ceil(block) * block, height: n as u32 * block, depth_or_array_layers: 1 },
            );
            self.copies += 1;
            self.pool.copies.fetch_add(1, Ordering::Relaxed);
            r0 += n;
        }
        Ok(())
    }
    /// Submit the recorded copies of the current chunk and hand the chunk back to the pool
    /// once the GPU has read it (map callback).
    fn flush(&mut self) -> Result<Option<wgpu::SubmissionIndex>> {
        let Some(chunk) = self.chunk.take() else { return Ok(None) };
        chunk.unmap();
        let encoder = self.encoder.take();
        let index = self.pool.queue.submit(encoder.map(|e| e.finish()));
        // Even a rejected submit leaves the chunk unmapped. Return it through the same callback.
        let ready = self.pool.ready.clone();
        let back = chunk.clone();
        chunk.map_async(wgpu::MapMode::Write, .., move |r| {
            if r.is_ok() {
                ready.lock().unwrap_or_else(|e| e.into_inner()).push(back);
            }
        });
        self.used = 0;
        let index = index.ok_or_else(|| AssetError(format!("{STAGING_LABEL}: upload submission failed")))?;
        self.submits += 1;
        self.pool.submits.fetch_add(1, Ordering::Relaxed);
        Ok(Some(index))
    }
    fn finish(mut self) -> Result<(u32, u32)> {
        self.flush()?;
        let _ = self.pool.device.poll(wgpu::PollType::Poll);
        self.gate.take();
        Ok((self.copies, self.submits))
    }
}

impl Drop for Upload<'_> {
    /// An upload abandoned on error returns its open chunk (still mapped, nothing submitted).
    fn drop(&mut self) {
        if let Some(c) = self.chunk.take() {
            self.pool.ready.lock().unwrap_or_else(|e| e.into_inner()).push(c);
        }
    }
}

/// Snapshot for the A0 memory line (by label).
#[derive(Clone, Debug, serde::Serialize)]
pub struct MapAssetsMemory {
    pub staging_label: &'static str,
    pub staging: StagingStats,
    pub models: Occupancy,
    pub textures: Occupancy,
}
impl MapAssetsMemory {
    pub fn line(&self) -> String {
        let mib = |b: u64| b as f64 / 1048576.0;
        format!(
            "{} {}x{:.0}MiB alive={:.0}MiB bound={:.0}MiB waits={} | assets models leased={} ({:.1}MiB) grace={} ({:.1}MiB) | textures leased={} ({:.1}MiB) grace={} ({:.1}MiB)",
            self.staging_label,
            self.staging.chunks_alive,
            mib(STAGING_CHUNK),
            mib(self.staging.bytes_alive),
            mib(self.staging.bound_bytes),
            self.staging.waits,
            self.models.leased_entries,
            mib(self.models.leased_bytes as u64),
            self.models.grace_entries,
            mib(self.models.grace_bytes as u64),
            self.textures.leased_entries,
            mib(self.textures.leased_bytes as u64),
            self.textures.grace_entries,
            mib(self.textures.grace_bytes as u64),
        )
    }
}

/// GPU asset cache by game path (models and textures).
pub struct MapAssets {
    device: wgpu::Device,
    catalog: Arc<SourceCatalog>,
    pub staging: StagingPool,
    pub models: Arc<AssetCache<GpuModel>>,
    pub textures: Arc<AssetCache<GpuTexture>>,
    /// Read models with the folder loader's part rule instead of the asset catalogue's own
    /// (see [`Self::with_folder_part_rule`]).
    folder_part_rule: bool,
}

impl MapAssets {
    /// `grace_budget`: device bytes of released assets kept for revival, per cache.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, catalog: Arc<SourceCatalog>, grace_budget: usize) -> Self {
        Self { staging: StagingPool::new(device.clone(), queue), device, catalog, models: AssetCache::new(grace_budget), textures: AssetCache::new(grace_budget), folder_part_rule: false }
    }
    /// Read models with the from_window_sources folder loader's part rule (first part per mesh name):
    /// required when draws are resolved from a folder catalogue, whose part ordinals count only
    /// the first part of each name. Without it a model with a repeated part name shifts ordinals.
    pub fn with_folder_part_rule(mut self) -> Self {
        self.folder_part_rule = true;
        self
    }
    pub fn memory(&self) -> MapAssetsMemory {
        MapAssetsMemory { staging_label: STAGING_LABEL, staging: self.staging.stats(), models: self.models.occupancy(), textures: self.textures.occupancy() }
    }
    /// The device copy of model `key` (catalogue model key), loading it on a miss.
    pub fn model(&self, key: &str) -> Result<Lease<GpuModel>> {
        self.models.get(key, |k| self.load_model(k))
    }
    /// The device copy of texture `path`, loading it on a miss.
    pub fn texture(&self, path: &str) -> Result<Lease<GpuTexture>> {
        self.textures.get(path, |k| self.load_texture(k))
    }

    fn load_model(&self, key: &str) -> Result<([u8; 16], usize, GpuModel)> {
        let file = if self.folder_part_rule { ModelFile::read_with(&self.catalog, key, true) } else { ModelFile::read(&self.catalog, key) };
        let file = file.map_err(|e| AssetError(e.to_string()))?;
        let cpu_read_bytes = file.cpu_bytes();
        let mut raw = Vec::with_capacity(file.raw_count());
        let mut end = 0u64;
        for i in 0..file.raw_count() {
            raw.push(match file.raw_vertices(i) {
                Some((b, stride, count)) => {
                    let offset = align(end, VERTEX_ALIGN);
                    end = offset + b.len() as u64;
                    Some(RawRange { offset, bytes: b.len() as u64, stride, count })
                }
                None => None,
            });
        }
        let mut parts = Vec::with_capacity(file.part_count());
        let mut first = 0u32;
        for o in 0..file.part_count() {
            let p = file.part(o);
            let n = u32::try_from(p.indices.len()).map_err(|_| AssetError("index count".into()))?;
            parts.push(PartRange { name: p.name.clone(), render_layer: p.render_layer, raw_mesh: p.raw_mesh as u32, first_index: first, index_count: n });
            first = first.checked_add(n).ok_or_else(|| AssetError("index total".into()))?;
        }
        let vbytes = align(end, 4).max(4);
        let ibytes = (first as u64 * 4).max(4);
        let usage = wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        let vertices = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("assets-model-vertices"), size: vbytes, usage: usage | wgpu::BufferUsages::VERTEX, mapped_at_creation: false });
        let indices = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("assets-model-indices"), size: ibytes, usage: usage | wgpu::BufferUsages::INDEX, mapped_at_creation: false });
        let (ckey, ckey_source) = match self.catalog.content_key(key) {
            Some(k) => (Some(k), CkeySource::Storage),
            None => (None, CkeySource::Md5Uploaded),
        };
        let mut md5_input = if ckey.is_none() { Some(Vec::new()) } else { None };
        let mut up = self.staging.begin();
        for (i, r) in raw.iter().enumerate() {
            if let Some(r) = r {
                let (b, _, _) = file.raw_vertices(i).expect("vertex block");
                up.buffer(&vertices, r.offset, b)?;
                if let Some(m) = md5_input.as_mut() {
                    m.extend_from_slice(b);
                }
            }
        }
        for (o, p) in parts.iter().enumerate() {
            let words: &[u8] = cast_slice(file.index_words(o));
            up.buffer(&indices, p.first_index as u64 * 4, words)?;
            if let Some(m) = md5_input.as_mut() {
                m.extend_from_slice(words);
            }
        }
        // CPU bytes dropped at submit: the read is released before the copies are submitted.
        drop(file);
        let (staging_copies, submits) = up.finish()?;
        let ckey = ckey.unwrap_or_else(|| content_key(md5_input.as_deref().unwrap_or(&[])));
        let gpu_bytes = vbytes + ibytes;
        let facts = AssetFacts { path: key.into(), ckey_source, cpu_read_bytes, gpu_bytes, staging_copies, submits };
        Ok((ckey, gpu_bytes as usize, GpuModel { vertices, indices, raw, parts, facts }))
    }

    fn load_texture(&self, path: &str) -> Result<([u8; 16], usize, GpuTexture)> {
        let file = TextureRead::read(&self.catalog, path).map_err(|e| AssetError(e.to_string()))?;
        let dxgi = file.dxgi().ok_or_else(|| AssetError(format!("{path}: texture tag {} has no admitted binding format", file.tag())))?;
        let (format, block, block_bytes) = dxgi_format(dxgi).expect("admitted format");
        if !self.device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC) {
            return bad("TEXTURE_COMPRESSION_BC absent");
        }
        let (width, height, mips) = (file.width(), file.height(), file.mips() as u32);
        if width == 0 || height == 0 || mips == 0 {
            return bad(format!("{path}: empty texture"));
        }
        let mut gpu_bytes = 0u64;
        let mut layout = Vec::with_capacity(mips as usize);
        for m in 0..mips {
            let (w, h) = ((width >> m).max(1), (height >> m).max(1));
            let row = w.div_ceil(block) * block_bytes;
            let rows = h.div_ceil(block);
            let want = row as usize * rows as usize;
            if file.level(m as usize).len() != want {
                return bad(format!("{path}: mip {m} holds {} bytes, {w}x{h} needs {want}", file.level(m as usize).len()));
            }
            gpu_bytes += want as u64;
            layout.push((w, row));
        }
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("assets-texture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let (ckey, ckey_source) = match self.catalog.content_key(path) {
            Some(k) => (k, CkeySource::Storage),
            None => (content_key(file.bytes()), CkeySource::Md5Uploaded),
        };
        let cpu_read_bytes = file.file_bytes();
        let mut up = self.staging.begin();
        for (m, &(w, row)) in layout.iter().enumerate() {
            up.texture_mip(&texture, m as u32, block, w, row, file.level(m))?;
        }
        drop(file);
        let (staging_copies, submits) = up.finish()?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor { label: Some("assets-texture"), ..Default::default() });
        let facts = AssetFacts { path: path.into(), ckey_source, cpu_read_bytes, gpu_bytes, staging_copies, submits };
        Ok((ckey, gpu_bytes as usize, GpuTexture { texture, view, format, dxgi, width, height, mips, facts }))
    }
}
