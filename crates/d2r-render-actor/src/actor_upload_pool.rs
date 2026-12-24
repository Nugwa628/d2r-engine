//! Device-local images for immutable actor material bindings. Only published payload
//! sets own cells. A caller's cloned wgpu view or bind group keeps its texture alive
//! independently after the payload retires.
use crate::{
    Error, Result,
    map_actor::{actor_texture_descriptor, create_actor_view},
    map_terrain::pollster_block,
};
use d2r_assets::texture::Texture;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    // Anonymous descriptor as passed to create_texture_with_data. Every entry uses
    // LayerMajor order and the same default, full-resource view in create_actor_view.
    descriptor: wgpu::TextureDescriptor<'static>,
    bytes: [u8; 32],
}

impl Key {
    fn new(texture: &Texture) -> Result<Self> {
        let descriptor = actor_texture_descriptor(texture)?;
        let mut hash = Sha256::new();
        for mip in &texture.mips {
            hash.update(&mip.bytes);
        }
        Ok(Self {
            descriptor,
            bytes: hash.finalize().into(),
        })
    }
}

#[derive(Default)]
struct Cell {
    upload: Mutex<()>,
    ready: OnceLock<wgpu::TextureView>,
}

type Rows = Vec<(String, Arc<Cell>)>;

#[derive(Clone, Default)]
pub(super) struct Images(Arc<Rows>);

impl Images {
    /// Drops the set and returns the bytes of its images that no other set shares.
    pub(super) fn release(self) -> u64 {
        Arc::into_inner(self.0).into_iter().flatten()
            .filter_map(|(_, cell)| Arc::into_inner(cell)?.ready.into_inner())
            .map(|view| crate::gpumem::texture_bytes(view.texture()))
            .sum()
    }

    pub(super) fn views(&self) -> super::Views {
        self.0
            .iter()
            .map(|(path, cell)| {
                (
                    path.clone(),
                    cell.ready.get().expect("published actor view").clone(),
                )
            })
            .collect()
    }
}

pub(super) struct Pool {
    cells: Mutex<HashMap<Key, Weak<Cell>>>,
    reuse: bool,
    trace: bool,
}

impl Pool {
    pub(super) fn new() -> Self {
        Self {
            cells: Mutex::default(),
            reuse: std::env::var_os("D2R_ACTOR_UPLOAD_REUSE").is_none_or(|v| v != "0"),
            trace: std::env::var_os("D2R_ACTOR_UPLOAD_TRACE").is_some_and(|v| v == "1"),
        }
    }

    fn cell(&self, key: &Key) -> Arc<Cell> {
        let mut cells = self.cells.lock().unwrap();
        if let Some(live) = cells.get(key).and_then(Weak::upgrade) {
            return live;
        }
        cells.retain(|_, entry| entry.strong_count() > 0);
        let cell = Arc::new(Cell::default());
        cells.insert(key.clone(), Arc::downgrade(&cell));
        cell
    }

    pub(super) fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u64,
        textures: &[(String, Texture)],
    ) -> Result<Images> {
        let mut rows = Vec::with_capacity(textures.len());
        for (path, texture) in textures {
            let selected = d2r_assets::texture::TextureQuality::startup().image(path, texture);
            let texture = selected.as_ref();
            let key = Key::new(texture)?;
            let cell = if self.reuse {
                self.cell(&key)
            } else {
                Arc::default()
            };
            // Only contenders for this particular image wait on its device allocation.
            let guard = cell.upload.lock().unwrap();
            let hit = cell.ready.get().is_some();
            if !hit {
                let scopes = [
                    wgpu::ErrorFilter::OutOfMemory,
                    wgpu::ErrorFilter::Internal,
                    wgpu::ErrorFilter::Validation,
                ]
                .map(|filter| device.push_error_scope(filter));
                let view = create_actor_view(device, queue, path, texture, &key.descriptor);
                let error = scopes
                    .into_iter()
                    .rev()
                    .filter_map(|scope| pollster_block(scope.pop()))
                    .last();
                if let Some(error) = error {
                    return Err(Error::Invalid(format!(
                        "actor texture upload failed for {path}: {error}"
                    )));
                }
                cell.ready.set(view).expect("exclusive actor texture publication");
            }
            drop(guard);
            if self.trace {
                trace_upload(Some(id), path, texture, &key, cell.ready.get().unwrap(), hit);
            }
            rows.push((path.clone(), cell));
        }
        Ok(Images(Arc::new(rows)))
    }
}

/// Direct uploads (including Bestiary) participate in the audit without joining the pool.
pub(crate) fn trace_direct_upload(path: &str, texture: &Texture, view: &wgpu::TextureView) {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("D2R_ACTOR_UPLOAD_TRACE").is_some_and(|v| v == "1")) {
        if let Ok(key) = Key::new(texture) {
            trace_upload(None, path, texture, &key, view, false);
        }
    }
}

fn trace_upload(
    id: Option<u64>,
    path: &str,
    texture: &Texture,
    key: &Key,
    view: &wgpu::TextureView,
    hit: bool,
) {
    let sha: String = key.bytes.iter().map(|b| format!("{b:02x}")).collect();
    println!(
        "906 ACTORUPLOAD {}",
        serde_json::json!({
            "path": path, "payload": id, "hit": hit, "sha256": sha,
            "format": format!("{:?}", key.descriptor.format),
            "width": texture.width, "height": texture.height,
            "mipBytes": texture.mips.iter().map(|m| m.bytes.len()).collect::<Vec<_>>(),
            "view": "D2,all-mips,all-aspects,one-layer,inherited-format-and-usage",
            "layout": "LayerMajor,one-sample,TEXTURE_BINDING|COPY_DST,no-view-formats",
            "viewHandle": format!("{:?}", view),
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_assets::texture::{Format, Mip};

    #[test]
    fn upload_identity_and_weak_retirement() {
        let mut texture = Texture {
            source_format: 57,
            format: Format::Bc1,
            width: 4,
            height: 4,
            mips: vec![Mip {
                width: 4,
                height: 4,
                bytes: Arc::from([1; 8]),
            }],
        };
        let key = Key::new(&texture).unwrap();
        let pool = Pool::new();
        let first = pool.cell(&key);
        assert!(Arc::ptr_eq(&first, &pool.cell(&key)));
        assert!(!Arc::ptr_eq(&first, &Pool::new().cell(&key)));
        texture.source_format = 58;
        assert_ne!(key, Key::new(&texture).unwrap());
        texture.source_format = 57;
        texture.mips[0].bytes = Arc::from([2; 8]);
        let changed = Key::new(&texture).unwrap();
        assert_ne!(key, changed);
        let weak = Arc::downgrade(&first);
        drop(first);
        assert!(weak.upgrade().is_none());
        let _next = pool.cell(&changed);
        assert!(!pool.cells.lock().unwrap().contains_key(&key));
        texture.mips.push(texture.mips[0].clone());
        assert_ne!(changed, Key::new(&texture).unwrap());
    }
}

#[cfg(test)]
mod device_tests {
    use super::super::{AheadViews, for_device};
    use super::*;
    use crate::actor_mips::ActorTexturePayload;
    use d2r_assets::texture::{Format, Mip};

    fn payload(path: &str, value: u8) -> Arc<ActorTexturePayload> {
        let texture = Texture {
            source_format: 31,
            format: Format::Rgba8,
            width: 1,
            height: 1,
            mips: vec![Mip {
                width: 1,
                height: 1,
                bytes: Arc::from([value; 4]),
            }],
        };
        Arc::new(ActorTexturePayload::resident(vec![(
            path.to_owned(),
            texture,
        )]))
    }

    #[test]
    #[ignore = "requires an arbitrated DX12 GPU and upload reuse enabled"]
    fn separate_sets_share_only_live_identical_images_on_their_device() {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster_block(instance.request_adapter(&Default::default())).unwrap();
        let first = payload("first", 2);
        let alias = payload("alias", 2);
        let changed = payload("first", 3);
        let mut previous = None;
        for _ in 0..2 {
            let (device, queue) = pollster_block(adapter.request_device(&Default::default())).unwrap();
            let scene = AheadViews::new(&device, &queue);
            assert!(Arc::ptr_eq(&scene, &AheadViews::new(&device, &queue)));
            let (a, b) = std::thread::scope(|s| {
                let worker = s.spawn(|| scene.get_or_upload("worker", &first).unwrap());
                let b = scene.get_or_upload("inline", &alias).unwrap();
                (worker.join().unwrap(), b)
            });
            assert_eq!(a[0].1, b[0].1);
            assert_ne!(a[0].0, b[0].0);
            let c = scene.get_or_upload("changed", &changed).unwrap();
            assert_ne!(a[0].1, c[0].1);
            if let Some(old) = previous.take() {
                assert_ne!(a[0].1, old);
            }
            previous = Some(a[0].1.clone());
            let retired = payload("temporary", 4);
            let old = scene.get_or_upload("temporary", &retired).unwrap();
            drop(retired);
            let next = payload("prune", 5);
            scene.get_or_upload("prune", &next).unwrap();
            let new = scene.get_or_upload("replacement", &payload("again", 4)).unwrap();
            assert_ne!(old[0].1, new[0].1);
            assert_eq!(first.retained_mip_bytes(), 4);
            drop(scene);
            assert!(for_device(&device).is_none());
        }
    }
}
