//! One mixed-depth snapshot at terrain colour EQUAL. Unproject every nonclear pixel
//! centre with the inverse jittered projection (row vectors, D3D z, divide by w).
//! Inverse view gives world space. Flip view Z for the first three packed float4
//! rows and minimise max(abs(local)) - 0.5. Only a robustly positive minimum
//! excludes visible terrain contact in this frame. Inside samples can also
//! belong to other opaque geometry.
use super::{AuthoredFrame, Decals, dr};
use crate::{map_display::Plane, map_terrain as terrain, world_host::source::Any};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs::File, io::Write, path::PathBuf, sync::mpsc, time::Duration};

const DIR: &str = "D2R_DECAL_CONTACT_DIR";
const BLOOD: &str = "data/hd/vfx/particles/missiles/blood_large_02/vfx_BloodLarge_2.particles";
const GUTS: &str =
    "data/hd/vfx/particles/missiles/corpse_explode_guts/vfx_corpse_explosion.particles";

pub(super) fn open() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(DIR)?);
    if !dir.is_absolute()
        || !dir.is_dir()
        || dir.join("contact.json").exists()
        || dir.join("contact.d32").exists()
    {
        eprintln!("{DIR} requires an existing absolute directory with fresh contact paths");
        return None;
    }
    if !std::env::var("D2R_DECAL_TRACE").is_ok_and(|v| v == "1")
        || !crate::terrain_decals::diag().is_empty()
        || std::env::var_os("D2R_DECAL_PROBE").is_some()
    {
        eprintln!("{DIR} requires D2R_DECAL_TRACE=1 and unmodified decal records and shader");
        return None;
    }
    Some(dir)
}

// Use the very receipts reported by Decals. The cast's most recent select
// and the blood simulation need not have the same VM tick.
fn select(events: &[Value], count: usize) -> Option<Vec<&Value>> {
    let mut instances = BTreeSet::new();
    let mut indices = BTreeSet::new();
    let mut control = false;
    let mut selected = Vec::new();
    for event in events {
        let Some(key) = event["program"].as_str() else {
            continue;
        };
        let blood = key.eq_ignore_ascii_case(BLOOD) && event["instance"].is_u64();
        let guts = key.eq_ignore_ascii_case(GUTS) && event["cast_serial"].is_u64();
        if !blood && !guts {
            continue;
        }
        let tick = event["vm_tick"].as_u64()?;
        let accepted = event["projection"]["accepted"].as_array()?;
        for sample in accepted {
            let record = sample["record"].as_u64()?;
            if record >= count as u64 || !indices.insert(record) {
                return None;
            }
            if blood && sample["layer"] == 4 {
                if tick < 30 {
                    return None;
                }
                instances.insert(event["instance"].as_u64()?);
            }
            control |= guts && sample["layer"] == 8;
        }
        if !accepted.is_empty() {
            selected.push(event);
        }
    }
    (instances.len() == 3 && control).then_some(selected)
}

fn metadata(
    camera: &AuthoredFrame,
    frame: u64,
    windows: usize,
    stride: u32,
    records: &[[u8; 112]],
    events: &[&Value],
) -> Value {
    let hex = |r: &[u8; 112]| r.iter().map(|b| format!("{b:02x}")).collect::<String>();
    json!({
        "schema":"d2r-contact-v1", "pid":std::process::id(), "frame":frame,
        "pass":"terrain_colour_equal", "mixed_depth":true, "bank_bit16":true,
        "width":camera.width, "height":camera.height, "bytes_per_row":stride,
        "format":"Depth32Float", "clear":terrain::HOST_DEPTH.clear(), "reversed":true,
        "view_bits":camera.view.map(f32::to_bits), "projection_bits":camera.projection.map(f32::to_bits),
        "terrain_draws_encoded":windows, "packed_records":records.len(),
        "records_hex":records.iter().map(hex).collect::<Vec<_>>(), "events":events,
    })
}

pub struct Readback {
    dir: PathBuf,
    plane: Plane,
    meta: Value,
}

pub fn record(
    d: &mut Decals,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    camera: &AuthoredFrame,
    frame: u64,
    windows: usize,
) -> Option<Box<Readback>> {
    if windows == 0 || !d.terrain.colour_last || d.pipeline().is_none() {
        return None;
    }
    let records = d.receiver.frame.records();
    let events = select(d.trace.as_deref()?, records.len())?;
    let dir = d.contact_dir.take()?;
    let depth = view.texture();
    if !dr::bank_bit()
        || terrain::HOST_DEPTH != terrain::DepthConvention::Reversed
        || !matches!(depth.format(), wgpu::TextureFormat::Depth32Float | wgpu::TextureFormat::Depth32FloatStencil8)
        || depth.sample_count() != 1
        || depth.depth_or_array_layers() != 1
        || !depth.usage().contains(wgpu::TextureUsages::COPY_SRC)
        || (depth.width(), depth.height()) != (camera.width, camera.height)
        || u64::from((depth.width() * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT))
            * u64::from(depth.height())
            > device.limits().max_buffer_size
    {
        eprintln!(
            "{DIR} frame {frame} requires bank bit 16 and a copyable, matching, single-sample reversed D32 target"
        );
        return None;
    }
    let plane = Plane::copy(device, encoder, "terrain decal depth", depth, 4);
    let meta = metadata(camera, frame, windows, plane.padded_row, records, &events);
    Some(Box::new(Readback { dir, plane, meta }))
}

impl Readback {
    // Called after ordered submission, including the early-submit paths. Preserve
    // the padded buffer verbatim and publish the sidecar last. Never overwrite.
    pub fn finish(mut self: Box<Self>, device: &wgpu::Device) -> Result<(), Any> {
        let slice = self.plane.buffer.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(10)),
        })?;
        rx.recv_timeout(Duration::from_secs(10))??;
        let bytes = slice.get_mapped_range()?;
        self.meta["depth_sha256"] = json!(format!("{:x}", Sha256::digest(&*bytes)));
        File::create_new(self.dir.join("contact.d32"))?.write_all(&bytes)?;
        drop(bytes);
        self.plane.buffer.unmap();
        File::create_new(self.dir.join("contact.json"))?
            .write_all(&serde_json::to_vec(&self.meta)?)?;
        println!(
            "906 terrain decal mixed depth frame {} saved in {:?}",
            self.meta["frame"], self.dir
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipts() -> Vec<Value> {
        let mut events: Vec<_> = (1..=3)
            .map(|id| {
                json!({
                    "program":BLOOD, "instance":id, "vm_tick":30,
                    "projection":{"accepted":[{"layer":4,"record":id}]}
                })
            })
            .collect();
        events.push(json!({"preset_decals":{}}));
        events.push(json!({
            "program":GUTS, "cast_serial":(1u64 << 43) + 99, "vm_tick":19,
            "projection":{"accepted":[{"layer":6,"record":4},{"layer":8,"record":5}]}
        }));
        events
    }

    #[test]
    fn requires_distinct_accepted_boxes_and_control() {
        let events = receipts();
        assert!(select(&events, 5).is_none());
        assert!(select(&events[..4], 6).is_none());
        for (index, pointer, value) in [
            (0usize, "/vm_tick", json!(29)),
            (0, "/instance", json!(2)),
            (0, "/projection/accepted", json!([])),
            (0, "/projection/accepted/0/layer", json!(3)),
            (4, "/projection/accepted/1/record", json!(1)),
            (4, "/projection/accepted/1/layer", json!(4)),
            (4, "/program", json!("another.particles")),
            (4, "/cast_serial", Value::Null),
        ] {
            let mut changed = events.clone();
            *changed[index].pointer_mut(pointer).unwrap() = value;
            assert!(select(&changed, 6).is_none(), "{pointer}");
        }
    }

    #[test]
    fn preserves_camera_bits_stride_and_record_indices() {
        let events = receipts();
        let selected = select(&events, 6).unwrap();
        let mut records = [[0u8; 112]; 6];
        records[5][..4].copy_from_slice(&(-1.25f32).to_le_bytes());
        records[5][111] = 0xfe;
        let mut camera = AuthoredFrame {
            width: 65,
            height: 3,
            seconds: 0.,
            view: [0.; 16],
            projection: [0.; 16],
        };
        camera.view[12] = -0.;
        camera.projection[8] = f32::from_bits(0xba012345);
        let meta = metadata(&camera, 42, 11, 512, &records, &selected);
        let parsed: Value = serde_json::from_slice(&serde_json::to_vec(&meta).unwrap()).unwrap();
        assert_eq!(parsed["frame"], 42);
        assert_eq!(parsed["mixed_depth"], true);
        assert_eq!(parsed["bytes_per_row"], 512);
        assert_eq!(parsed["view_bits"][12], 0x80000000u32);
        assert_eq!(parsed["projection_bits"][8], 0xba012345u32);
        assert_eq!(parsed["events"].as_array().unwrap().len(), 4);
        assert_eq!(parsed["events"][3], events[4]);
        let index = parsed["events"][3]["projection"]["accepted"][1]["record"]
            .as_u64()
            .unwrap();
        assert_eq!(
            parsed["records_hex"][index as usize],
            format!("0000a0bf{}fe", "00".repeat(107))
        );
    }
}
