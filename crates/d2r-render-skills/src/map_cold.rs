//! The cold state's colour shift on a chilled, living monster (the blue chill tint;
//! user bug "Blizzard hit on a monster", zip -20). On by default; `D2R_COLD_TINT=0` turns it off.
//!
//! PORT (original data only, no authored colour):
//! - state row: `data/global/excel/states.txt` row `cold` (`colorpri` 100, `colorshift` 108). The
//!   highest `colorpri` among the unit's active states wins (wiki Monsters/Fallen animation and
//!   states, "Cold, poison and freeze"); the viewer's only colour state on a monster is `cold`.
//! - transform: `colorshift` is ONE-based into `data/hd/global/palette/transforms.json`
//!   (108 -> index 107 `ColorTransform_ColdFrozen`: colorAdjustment (0,-1,0.03,0.3), zero hue and
//!   saturation vectors, colorTint (0,0.03137255,1,1)).
//! - packing: the native vec4 setters at 0x00/0x10/../0x50 in the order colorAdjustment,
//!   hueAdjustment0, hueAdjustment1, satAdjustment0, satAdjustment1, colorTint (one 96-byte block);
//!   the material composer copies the block to all three colour channels and writes the mask
//!   floor 1.0 at +0x148 (fallen bounded execution: status-108-composed.bin).
//! - consumer: PS CB2 rows 0..17 (three blocks) and CB2[20].z (`max(MaskTexture, CB2[20].z)`), as
//!   the fallen status render uploads them into the body PS8 constants (transform 0..0x11F plus
//!   the mask floor at 0x148). The Standard `ps_models_p` key 0 that draws the cows reads neither,
//!   so a chilled cow is drawn with the VariantMaterial body permutation `ps_models_p` key 8 (the
//!   Fallen body PS8; Diablo's VariantMaterial request key 8, request-proof), translated from the
//!   installed container under the map authority `map_variant_body`.
//!
//! HYPOTHESIS: the Hell Bovine body requests the same key-8 permutation as the Fallen and Diablo
//! bodies (its own request is not determined). HOST POLICY: t13 (MaskTexture) is the group's own
//! MaskTexture when it has one, else its albedo; with the mask floor 1.0 the program's
//! `max(t13, 1.0)` is 1 for any UNORM texture, so the bound image does not change the result.
//! UNRESOLVED: the final native draw-consumer binding of the composed record (wiki); fur shells and
//! the frozen pose are not tinted / held here. pf_d: the held items take the shift (`held_cb2`).
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

/// Off switch (`0` = off).
pub const COLD_TINT_ENV: &str = "D2R_COLD_TINT";
pub fn cold_tint_on() -> bool {
    !std::env::var(COLD_TINT_ENV).is_ok_and(|v| v.trim() == "0")
}
/// Which units draw with the cold colour shift (states.txt `cold` and `freeze` share colorpri 100 /
/// colorshift 108): a living chilled unit (`cold` has no monstaydeath, so a corpse loses it), or a unit with
/// `STATE_FREEZE`, `frozen` = monster's `frozen_until` / `frozen_now`: a living frozen unit, or a unit that
/// died frozen (`u64::MAX`, states.txt `freeze` monstaydeath 1: the corpse keeps it). PORT of the data rows.
pub fn cold_look(live: bool, chilled: bool, frozen: Option<u64>) -> bool {
    (live && chilled) || frozen.is_some()
}
/// order3: `D2R_POISON_LOOK=0` turns the poison colour shift off (the cold one stays).
pub const POISON_LOOK_ENV: &str = "D2R_POISON_LOOK";
pub fn poison_look_on() -> bool {
    !std::env::var(POISON_LOOK_ENV).is_ok_and(|v| v.trim() == "0")
}
/// order3: the colour rows of the monster states the viewer has (states.txt `colorpri` / `colorshift`, None = the
/// row has no colour shift), in states.txt row order (freeze 1, poison 2, cold 11).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColourStates {
    pub freeze: Option<(i32, u32)>,
    pub poison: Option<(i32, u32)>,
    pub cold: Option<(i32, u32)>,
}
impl ColourStates {
    pub fn parse(states_txt: &str) -> Result<Self, String> {
        Ok(Self { freeze: state_colour(states_txt, "freeze")?, poison: state_colour(states_txt, "poison")?, cold: state_colour(states_txt, "cold")? })
    }
}
/// order3: the colour shift a monster draws with (PORT, wiki Monsters/Fallen animation and states: the highest
/// `colorpri` among the unit's active colour states wins). Active: `STATE_FREEZE` (`frozen`, kept on the corpse:
/// monstaydeath 1), `STATE_COLD` (`chilled`, living only), `STATE_POISON` (`poisoned` = monster's
/// `poisoned_now`, living only: states.txt `poison` has no monstaydeath; off with `D2R_POISON_LOOK=0`).
/// HYPOTHESIS: on equal `colorpri` the lower states.txt row wins (freeze and cold share 100 / 108, so it does not
/// change the colour here). Returns (state, colorshift).
pub fn colour_look(st: &ColourStates, live: bool, chilled: bool, frozen: Option<u64>, poisoned: Option<u64>) -> Option<(&'static str, u32)> {
    let active = [("freeze", frozen.is_some(), st.freeze), ("poison", live && poisoned.is_some() && poison_look_on(), st.poison), ("cold", live && chilled, st.cold)];
    let mut best: Option<(&'static str, i32, u32)> = None;
    for (name, on, colour) in active {
        let Some((pri, shift)) = colour.filter(|_| on) else { continue };
        if best.is_none_or(|b| pri > b.1) {
            best = Some((name, pri, shift));
        }
    }
    best.map(|b| (b.0, b.2))
}
pub const STATES_TXT: &str = "data/global/excel/states.txt";
pub const TRANSFORMS_JSON: &str = "data/hd/global/palette/transforms.json";
/// Field order of one packed transform block (native vec4 setters at 0x00..0x50).
pub const TRANSFORM_FIELDS: [&str; 6] = ["colorAdjustment", "hueAdjustment0", "hueAdjustment1", "satAdjustment0", "satAdjustment1", "colorTint"];
pub use crate::map_hair::{BLOCK_BYTES, TRANSFORMS_BYTES};
/// PS CB2[20].z: the mask floor.
pub const MASK_FLOOR_AT: usize = 0x148;
/// `ps_models_p` permutation that reads the colour transforms (VariantMaterial body).
pub const VARIANT_BODY_KEY: u32 = 8;

/// The `colorpri` / `colorshift` of states.txt row `state` (None: no row or no colour shift).
pub fn state_colour(states_txt: &str, state: &str) -> Result<Option<(i32, u32)>, String> {
    let mut lines = states_txt.lines();
    let head: Vec<&str> = lines.next().ok_or("states.txt: empty")?.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n)).ok_or(format!("states.txt: no column {n}"));
    let (name, pri, shift) = (col("state")?, col("colorpri")?, col("colorshift")?);
    for l in lines {
        let c: Vec<&str> = l.split('\t').collect();
        if c.get(name).map(|s| s.trim()) != Some(state) {
            continue;
        }
        let num = |i: usize| c.get(i).map(|s| s.trim()).filter(|s| !s.is_empty()).map(|s| s.parse::<i64>().map_err(|e| format!("states.txt {state}: {e}"))).transpose();
        let (p, s) = (num(pri)?.unwrap_or(0), num(shift)?.unwrap_or(0));
        // Above 128 the transforms.json selector is 0 (pf_d: the monster's own custom entry, `custom_shifts`).
        return Ok((s > 0 && s <= 128).then_some((p as i32, s as u32)));
    }
    Ok(None)
}

/// every states.txt row with a valid `colorshift` (`1..=128`): `(state_name, colorpri, colorshift)`.
pub fn all_state_colours(states_txt: &str) -> Vec<(String, i32, u32)> {
    let mut lines = states_txt.lines();
    let Some(head_line) = lines.next() else { return Vec::new() };
    let head: Vec<&str> = head_line.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n));
    let (Some(name), Some(pri), Some(shift)) = (col("state"), col("colorpri"), col("colorshift")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for l in lines {
        let c: Vec<&str> = l.split('\t').collect();
        let st = c.get(name).map_or("", |s| s.trim());
        if st.is_empty() {
            continue;
        }
        let s = c.get(shift).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
        if s > 0 && s <= 128 {
            let p = c.get(pri).and_then(|v| v.trim().parse::<i32>().ok()).unwrap_or(0);
            out.push((st.to_owned(), p, s as u32));
        }
    }
    out
}

/// The packed 96-byte block of transforms.json entry `colorshift - 1` (one-based selector) and its name.
pub fn transform_block(transforms_json: &[u8], colorshift: u32) -> Result<(Vec<u8>, String), String> {
    let v: Value = serde_json::from_slice(transforms_json).map_err(|e| format!("transforms.json: {e}"))?;
    let list = v["transforms"].as_array().ok_or("transforms.json: no transforms list")?;
    let row = colorshift.checked_sub(1).and_then(|i| list.get(i as usize)).ok_or(format!("transforms.json: no entry for colorshift {colorshift} ({} entries)", list.len()))?;
    let mut out = Vec::with_capacity(BLOCK_BYTES);
    for f in TRANSFORM_FIELDS {
        for c in ["x", "y", "z", "w"] {
            let x = row[f][c].as_f64().ok_or(format!("transforms.json entry {}: {f}.{c}", colorshift - 1))? as f32;
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    Ok((out, row["name"].as_str().unwrap_or("").to_string()))
}

/// Softens high-luminance state shifts whose aggressive gamma (`w < 0.6`) flattens dark albedo into neon green.
pub fn tune_state_transform(block: &mut [u8]) {
    if block.len() != BLOCK_BYTES {
        return;
    }
    let f = |at: usize| f32::from_le_bytes(block[at..at + 4].try_into().unwrap());
    let adj_w = f(12);
    let (tr, tg, tb, tw) = (f(80), f(84), f(88), f(92));
    let tint_lum = 0.2126 * tr + 0.7152 * tg + 0.0722 * tb;
    if adj_w < 0.6 && tw > 0.5 && tint_lum > 0.35 {
        block[8..12].copy_from_slice(&(-0.15f32).to_le_bytes());
        block[12..16].copy_from_slice(&0.85f32.to_le_bytes());
        block[92..96].copy_from_slice(&0.80f32.to_le_bytes());
    }
}

/// Packed state colour transform block tuned for whole-unit `mask_floor = 1.0` rendering.
pub fn state_transform_block(transforms_json: &[u8], colorshift: u32) -> Result<(Vec<u8>, String), String> {
    let (mut block, name) = transform_block(transforms_json, colorshift)?;
    tune_state_transform(&mut block);
    Ok((block, name))
}

/// Whether a colour shift above 128 (states.txt `bind_demon`, `bind_demon_underling` and the Warlock demon
/// states, 130) draws the monster's own variant entry. Off: `D2R_COLOR_SHIFT_CUSTOM=0` (no tint above 128).
pub fn custom_shift_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_COLOR_SHIFT_CUSTOM").map_or(true, |v| v.trim() != "0"))
}

/// The composed rows (0..0x120) of every `customColorShiftEntries` entry of a monster's variant table
/// (`<class>_variant.json`), keyed by `colorShiftIndex`. SOURCE STATIC: for a
/// shift above 128 the global selector is 0, and the monster's own body and part entities take the entry with
/// `colorShiftIndex == shift`, one transform per channel (transforms 0, 1, 2 in channel order), mask floor 1.0. No
/// entry: no tint. Held items are never tinted above 128. An entry without exactly three transforms is skipped.
pub fn custom_shifts(variant_table: &[u8]) -> Result<std::collections::BTreeMap<u32, Vec<u8>>, String> {
    let v: Value = serde_json::from_slice(variant_table).map_err(|e| format!("variant table: {e}"))?;
    custom_rows(&v)
}

pub(crate) type VariantRows = [u8; TRANSFORMS_BYTES];

fn pack_channels(list: &[Value]) -> Result<VariantRows, String> {
    if list.len() != 3 {
        return Err(format!("expected three transforms, got {}", list.len()));
    }
    let mut rows = [0; TRANSFORMS_BYTES];
    for (channel, transform) in list.iter().enumerate() {
        for (field, name) in TRANSFORM_FIELDS.iter().enumerate() {
            for (lane, component) in ["x", "y", "z", "w"].iter().enumerate() {
                let value = transform[*name][*component].as_f64()
                    .ok_or_else(|| format!("channel {channel}: {name}.{component}"))? as f32;
                let at = channel * BLOCK_BYTES + field * 16 + lane * 4;
                rows[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    Ok(rows)
}

pub(crate) fn custom_rows(table: &Value) -> Result<std::collections::BTreeMap<u32, Vec<u8>>, String> {
    let mut out = std::collections::BTreeMap::new();
    for e in table["customColorShiftEntries"].as_array().into_iter().flatten() {
        let Some(index) = e["colorShiftIndex"].as_u64().and_then(|i| u32::try_from(i).ok()) else { continue };
        let Some(list) = e["entry"]["transforms"].as_array().filter(|l| l.len() == 3) else { continue };
        let rows = pack_channels(list).map_err(|e| format!("customColorShiftEntries {index}: {e}"))?;
        out.insert(index, rows.to_vec());
    }
    Ok(out)
}

pub(crate) fn variant_enabled(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

pub(crate) fn variant_entry(trans_lvl: i32) -> usize {
    trans_lvl.saturating_add(2).max(0) as usize
}

pub(crate) fn variant_rows(table: &Value, trans_lvl: i32, enabled: bool) -> Result<Option<VariantRows>, String> {
    if !enabled {
        return Ok(None);
    }
    let index = variant_entry(trans_lvl);
    let Some(entry) = table["entries"].get(index) else { return Ok(None) };
    let list = entry["transforms"].as_array().ok_or_else(|| format!("entry {index}: missing transforms"))?;
    let rows = pack_channels(list).map_err(|e| format!("entry {index}: {e}"))?;
    let identity = rows.chunks_exact(BLOCK_BYTES).all(|block| {
        block.chunks_exact(4).enumerate().all(|(lane, bytes)| {
            f32::from_le_bytes(bytes.try_into().unwrap()) == if lane == 3 { 1.0 } else { 0.0 }
        })
    });
    Ok((!identity).then_some(rows))
}

/// Whether a colour-shifted monster's held items take its colour shift. Off: `D2R_HELD_TINT=0`.
pub fn held_tint_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_HELD_TINT").map_or(true, |v| v.trim() != "0"))
}

/// The composed status constants: the block copied to the three channels (0..0x120).
pub fn composed(block: &[u8]) -> Result<Vec<u8>, String> {
    if block.len() != BLOCK_BYTES {
        return Err("transform block size".into());
    }
    Ok(block.repeat(3))
}

/// Patches a 1,536-byte PS CB2 (`root16`) slice in place with the status colour shift:
/// rows 0..17 = `transforms`, CB2[20].z (`+0x148`) = `1.0`.
pub fn apply_root16_slice(root16: &mut [u8], transforms: &[u8]) -> Result<(), String> {
    if root16.len() != 1536 || transforms.len() != TRANSFORMS_BYTES {
        return Err("root16 slice / composed transforms".into());
    }
    root16[..TRANSFORMS_BYTES].copy_from_slice(transforms);
    root16[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&1f32.to_le_bytes());
    Ok(())
}

/// Builds a patched 1,536-byte `root16` stack array directly from a whole28 `frame_bank`
/// without allocating or copying the 43 KiB bank.
pub fn patched_root16_from_bank(frame_bank: &[u8], transforms: &[u8]) -> Result<[u8; 1536], String> {
    let r16 = 16 * 1536;
    if frame_bank.len() < r16 + 1536 {
        return Err("whole28 bank".into());
    }
    let mut out = [0u8; 1536];
    out.copy_from_slice(&frame_bank[r16..r16 + 1536]);
    apply_root16_slice(&mut out, transforms)?;
    Ok(out)
}

/// PS CB2 (root 16 of a whole28 bank) with the colour shift: rows 0..17 = `transforms`, CB2[20].z = 1.0.
pub fn apply_root16(bank: &mut [u8], transforms: &[u8]) -> Result<(), String> {
    let r16 = 16 * 1536;
    if bank.len() < r16 + 1536 || transforms.len() != TRANSFORMS_BYTES {
        return Err("whole28 bank / composed transforms".into());
    }
    apply_root16_slice(&mut bank[r16..r16 + 1536], transforms)
}

/// Returns true when the 1,536-byte tinted `root16` slice must be uploaded and records `next` in `last`.
pub fn root16_needs_write(last: &mut Option<[u8; 1536]>, next: &[u8; 1536], skip_unchanged: bool) -> bool {
    if skip_unchanged && last.as_ref() == Some(next) {
        return false;
    }
    *last = Some(*next);
    true
}

pub(crate) fn body_root16(bank: &[u8], rows: &[u8]) -> Result<[u8; 1536], String> {
    patched_root16_from_bank(bank, rows)
}

// Report counters (play report `monsters.coldTint`).
static TINTED_COW_FRAMES: AtomicU64 = AtomicU64::new(0);
static CHILLED_UNTINTED_FRAMES: AtomicU64 = AtomicU64::new(0);
static POISON_TINTED_COW_FRAMES: AtomicU64 = AtomicU64::new(0);
static STATUS: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);
fn set_status(v: Value) {
    if let Ok(mut s) = STATUS.lock() {
        *s = Some(v);
    }
}
/// Play-report row.
pub fn report() -> Value {
    json!({"on": cold_tint_on(), "offSwitch": format!("{COLD_TINT_ENV}=0"),
        "tintedCowFrames": TINTED_COW_FRAMES.load(Ordering::Relaxed),
        "chilledUntintedCowFrames": CHILLED_UNTINTED_FRAMES.load(Ordering::Relaxed),
        "poisonTintedCowFrames": POISON_TINTED_COW_FRAMES.load(Ordering::Relaxed),
        "poisonOffSwitch": format!("{POISON_LOOK_ENV}=0"),
        "status": STATUS.lock().ok().and_then(|s| s.clone()),
        "rule": "PORT states.txt cold colorshift (one-based) -> transforms.json block x3 into PS CB2 rows 0..17 + mask floor CB2[20].z = 1.0, drawn with ps_models_p key 8 while the cold state holds on a living unit (freeze: also on the corpse); order3: the highest colorpri of freeze / poison / cold wins (poison colorshift 104 while poisoned_now holds on a living unit)"})
}

#[cfg(feature = "map-shadow")]
pub use gpu::*;
#[cfg(feature = "map-shadow")]
mod gpu {
    use super::*;
    use crate::map_actor::{ActorGpu, ActorSet, TerrainWindows, donor_inputs};
    use crate::map_standard::{StandardPipeline, StandardProgram, StandardWindow};
    use crate::map_terrain::BankRing;
    use d2r_shader_iridia::{self as compiler, Stage};
    use std::collections::BTreeMap;

    pub const VS_BIN: &str = "data/hd/shaders/vs_models_v.bin";
    pub const PS_BIN: &str = "data/hd/shaders/ps_models_p.bin";
    /// Images the map host binds for key 8: t10/t11/t12 maps, t13 MaskTexture, t34/t37 donor.
    pub const PHYSICAL_IMAGES: [u32; 6] = [10, 11, 12, 13, 34, 37];

    /// PS caller of key 8: the Standard map caller (`standard_translate::fragment_contract`)
    /// with the images the program declares (`declared`): physical slots bound, every other
    /// declared slot a typed NULL.
    fn fragment_contract(declared: &[u32]) -> compiler::resource_contract::CallerContract {
        use compiler::resource_contract::{RegisterClass as C, ResourceContractKind as K};
        let mut c = crate::standard_translate::fragment_contract();
        c.resources.retain(|r| r.class != C::ShaderResource || !matches!(r.resource, K::Texture { .. }));
        for &s in declared {
            let dimension = match s { 33 | 34 => "cube", 45..=48 => "d3", _ => "d2" };
            c.resources.push(compiler::resource_contract::ResourceContract { class: C::ShaderResource, register: s, space: 0, count: 1, group: 1, binding: 32 + s,
                resource: K::Texture { dimension: dimension.into(), arrayed: matches!(s, 39 | 40), multisampled: false, sample: "float".into() } });
        }
        c
    }
    fn words(p: &compiler::PreparedShader) -> Result<Vec<u8>, String> {
        match p.payload() {
            compiler::shader_payload::ShaderPayload::ControlledSpirv { words, .. } => Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect()),
            other => Err(format!("controlled SPIR-V payload expected, got {}", other.kind())),
        }
    }
    /// Translates `vs_models_v` key 0 + `ps_models_p` key 8 from the installed containers (pure).
    pub fn variant_body_program(vs_container: &[u8], ps_container: &[u8]) -> Result<(StandardProgram, Value), String> {
        use crate::alpha_threshold::{contract, source};
        let t0 = std::time::Instant::now();
        let vs = source(VS_BIN, vs_container, 0, Stage::Vertex)?;
        let ps = source(PS_BIN, ps_container, VARIANT_BODY_KEY, Stage::Fragment)?;
        let physical = contract(&ps, 1)?;
        let declared: Vec<u32> = physical.resources.iter().filter(|r| matches!(r.resource, compiler::resource_contract::ResourceContractKind::Texture { .. })).map(|r| r.register).collect();
        let nulls: Vec<u32> = declared.iter().copied().filter(|s| !PHYSICAL_IMAGES.contains(s)).collect();
        let missing: Vec<u32> = PHYSICAL_IMAGES.iter().copied().filter(|s| !declared.contains(s)).collect();
        if !missing.is_empty() {
            return Err(format!("ps_models_p#{VARIANT_BODY_KEY} does not declare the physical images {missing:?}"));
        }
        let cap = compiler::caller_projection::map_variant_body::MapVariantBodyCapability::seal(&vs, &ps, &nulls).map_err(|e| e.to_string())?;
        let fc = fragment_contract(&declared);
        let projected = compiler::projected_caller_contract(&ps, &fc, cap.projection()).map_err(|e| format!("variant body projection: {e}"))?;
        let draw = compiler::stage_link::DrawContract { revision: compiler::stage_link::DRAW_REVISION.into(), topology: "triangle-list".into(), base_group: 0, base_binding: 127 };
        let target = compiler::TargetContract { revision: "d2r-iridia50-target-v1".into(), backend: "vulkan".into(), max_bind_groups: 4, max_bindings_per_bind_group: 128, max_uniform_buffer_binding_size: 65536, max_storage_buffer_binding_size: 268_435_456, compute: None };
        let pair = compiler::prepare_controlled_graphics(compiler::caller_projection::map_variant_body::PROFILE, &vs, &ps, &crate::standard_translate::vertex_contract(), &projected, &draw, &target, Some(cap.projection()))
            .map_err(|e| format!("variant body pair: {e}"))?;
        let (v, f) = (words(&pair.vertex)?, words(&pair.fragment)?);
        let (vs_sha, ps_sha) = (compiler::sha256(&v), compiler::sha256(&f));
        use crate::map_standard as sm;
        let vertex = sm::reflect_stage(&v, &vs_sha, v.len() as u64, naga::ShaderStage::Vertex).map_err(|e| format!("variant body VS: {e}"))?;
        let fragment = sm::reflect_stage(&f, &ps_sha, f.len() as u64, naga::ShaderStage::Fragment).map_err(|e| format!("variant body PS: {e}"))?;
        let receipt = json!({"pair": format!("vs_models_v#0 + ps_models_p#{VARIANT_BODY_KEY}"), "authority": cap.receipt(), "declaredImages": declared, "nullImages": nulls,
            "vertexDxbc": vs.identity().dxbc_sha256, "pixelDxbc": ps.identity().dxbc_sha256, "payloadSha256": {"vertex": vs_sha, "pixel": ps_sha},
            "pixelBindings": fragment.bindings.iter().map(|r| format!("{}/{} {:?}", r.group, r.binding, r.kind)).collect::<Vec<_>>(), "translateMs": t0.elapsed().as_secs_f64() * 1e3});
        Ok((StandardProgram { vertex, fragment, receipt: receipt.clone() }, receipt))
    }

    pub fn variant_body_pipeline(device: &wgpu::Device, program: &StandardProgram, standard: &StandardPipeline) -> Result<StandardPipeline, String> {
        Ok(variant_body_shared(variant_body_compile(device, program)?, standard))
    }

    /// The variant body pipeline's compile alone (any thread); [`variant_body_shared`]
    /// then gives it the Standard pipeline's lights and samplers on the frame.
    pub fn variant_body_compile(device: &wgpu::Device, program: &StandardProgram) -> Result<StandardPipeline, String> {
        StandardPipeline::new(device, program).map_err(|error| format!("{error:?}"))
    }

    pub fn variant_body_shared(mut pipeline: StandardPipeline, standard: &StandardPipeline) -> StandardPipeline {
        pipeline.lights = standard.lights.clone();
        pipeline.use_samplers([standard.sampler(0).clone(), standard.sampler(1).clone()]);
        pipeline
    }

    /// One status-tinted monster's key-8 draw state: shares the primary [`ActorGpu`]'s GPU-skinned
    /// raw28 vertex/index buffers and per-mesh bone-palette group-0 bind groups (or raw20 VBs on
    /// the CPU fallback) with its own 1,536-byte tinted `root16` uniform buffer.
    pub struct ColdCow {
        gpu: ActorGpu,
        donor: String,
        skin4: bool,
        last_r16: Option<[u8; 1536]>,
    }

    /// Off-thread compile of the key-8 cold-tint pipeline (`=0`: inline in `ready`, as before).
    pub const COLD_AHEAD_ENV: &str = "D2R_COLD_AHEAD";
    /// Whether the key-8 cold-tint pipeline compiles off the frame thread ([`COLD_AHEAD_ENV`], default on).
    pub fn cold_ahead_on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| cold_ahead_value(std::env::var(COLD_AHEAD_ENV).ok().as_deref()))
    }
    /// [`cold_ahead_on`] for a value of the switch: only `0` turns it off.
    pub fn cold_ahead_value(v: Option<&str>) -> bool {
        v.map_or(true, |v| v.trim() != "0")
    }

    fn variant_skin_build(device: &wgpu::Device, body: &StandardPipeline, set: &ActorSet) -> Result<crate::map_actor::gpuskin::SkinPipeline, String> {
        use crate::map_actor::gpuskin::{key4_stage, SkinPipeline};
        let shaders = set.shaders.as_ref().ok_or("missing actor shaders")?;
        let stage = key4_stage(shaders, &device.limits()).map_err(|e| format!("variant vertex stage: {e:?}"))?;
        SkinPipeline::new(device, &body.actor_layouts().0[1], &body.ps, &body.ps_ir, &stage).map_err(|e| format!("variant skin pipeline: {e:?}"))
    }

    /// The cows' cold colour shift: the key-8 program (translated on a thread at load), its pipeline
    /// (lights and samplers shared with the Standard pipeline) and the composed transforms.
    pub struct ColdBodies {
        program: Option<std::sync::mpsc::Receiver<Result<(StandardProgram, Value), String>>>,
        compile: Option<std::sync::mpsc::Receiver<Result<(StandardPipeline, Value), String>>>,
        pipeline: Option<StandardPipeline>,
        variant_skin: std::sync::Arc<std::sync::OnceLock<Result<crate::map_actor::gpuskin::SkinPipeline, String>>>,
        variant_skin_asked: bool,
        /// Composed transforms by colorshift (cold / freeze 108; order3: poison 104).
        transforms: BTreeMap<u32, Vec<u8>>,
        /// The states' colour rows (order3); the cold row is cleared with `D2R_COLD_TINT=0`.
        states: ColourStates,
        poison_shift: Option<u32>,
        note: String,
        errors: u64,
        pub tinted_last_frame: usize,
        /// The held-item colour program (`ps_models_p` key 112, `equip::tint`), its compile and pipeline.
        item_program: Option<std::sync::mpsc::Receiver<Result<(StandardProgram, Value), String>>>,
        item_compile: Option<std::sync::mpsc::Receiver<Result<StandardPipeline, String>>>,
        item_pipeline: Option<StandardPipeline>,
        item_note: String,
    }
    impl ColdBodies {
        /// Reads the state rows and the transforms (original data), and starts the translation.
        pub fn new(read: &dyn Fn(&str) -> std::result::Result<Vec<u8>, String>) -> Self {
            let mut s = Self { program: None, compile: None, pipeline: None, variant_skin: Default::default(), variant_skin_asked: false, transforms: BTreeMap::new(), states: ColourStates::default(), poison_shift: None, note: String::new(), errors: 0, tinted_last_frame: 0,
                item_program: None, item_compile: None, item_pipeline: None, item_note: String::new() };
            let (cold_on, poison_on) = (cold_tint_on(), poison_look_on());
            if !cold_on && !poison_on && !cfg!(feature = "map-viewer") && !variant_enabled(std::env::var("D2R_VARIANT_COLOR").ok().as_deref()) {
                s.note = format!("{COLD_TINT_ENV}=0 and {POISON_LOOK_ENV}=0: colour shifts off");
                set_status(json!({"note": s.note}));
                return s;
            }
            let block_facts = |transforms: &[u8], state: &str, (pri, shift): (i32, u32)| -> std::result::Result<(Vec<u8>, Value), String> {
                let (block, name) = state_transform_block(transforms, shift)?;
                let t = composed(&block)?;
                let f: Vec<f32> = block.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                Ok((t, json!({"state": state, "colorpri": pri, "colorshift": shift, "transformIndex": shift - 1, "transform": name, "colorAdjustment": &f[0..4], "colorTint": &f[20..24]})))
            };
            let r = (|| -> std::result::Result<(Vec<(u32, Vec<u8>)>, ColourStates, Value), String> {
                let states_txt = String::from_utf8_lossy(&read(STATES_TXT)?).into_owned();
                let mut st = ColourStates::parse(&states_txt)?;
                let transforms = read(TRANSFORMS_JSON)?;
                let mut out = Vec::new();
                let mut facts = json!({});
                #[cfg(feature = "map-viewer")]
                {
                    use crate::map_cows::companion_revive_material as revive;
                    match revive::load(&states_txt, &transforms) {
                        Ok(composed) => out.push((revive::SHIFT, composed)),
                        Err(error) => println!("906 revive state body color unavailable: {error}"),
                    }
                }
                if cold_on {
                    let c = st.cold.ok_or("states.txt row cold has no colour shift")?;
                    let (t, mut f) = block_facts(&transforms, "cold", c)?;
                    // The freeze state draws with the same row when its colour equals cold's (it does: 100 / 108).
                    f["freezeColour"] = json!(st.freeze);
                    f["freezeSameTransform"] = json!(st.freeze == Some(c));
                    out.push((c.1, t));
                    facts = f;
                } else {
                    st.cold = None;
                    st.freeze = None;
                    facts["cold"] = json!(format!("{COLD_TINT_ENV}=0: cold tint off"));
                }
                if !poison_on {
                    st.poison = None;
                    facts["poison"] = json!(format!("{POISON_LOOK_ENV}=0: poison look off"));
                } else if let Some(p) = st.poison {
                    match block_facts(&transforms, "poison", p) {
                        Ok((t, f)) => {
                            out.push((p.1, t));
                            facts["poison"] = f;
                        }
                        Err(e) => {
                            st.poison = None;
                            facts["poison"] = json!(format!("WITHHELD ({e})"));
                        }
                    }
                } else {
                    facts["poison"] = json!("states.txt row poison has no colour shift");
                }
                // load every remaining valid states.txt `colorshift` (1..=128, e.g. `red` 91 -> 100,
                // `revive` 96 -> 73, Warlock sigils 192..=194 -> 103/106/107) so `stage_cow` never silently drops a
                // confirmed server monster colour shift.
                let mut loaded_shifts: std::collections::BTreeSet<u32> = out.iter().map(|(s, _)| *s).collect();
                let mut extra_shifts = Vec::new();
                for (_name, _pri, shift) in all_state_colours(&states_txt) {
                    if !loaded_shifts.insert(shift) {
                        continue;
                    }
                    if let Ok((block, _)) = state_transform_block(&transforms, shift)
                        && let Ok(composed) = composed(&block)
                    {
                        out.push((shift, composed));
                        extra_shifts.push(shift);
                    }
                }
                if !extra_shifts.is_empty() {
                    facts["extraShifts"] = json!(extra_shifts);
                }
                Ok((out, st, facts))
            })();
            let facts = match r {
                Ok((t, st, facts)) => {
                    s.poison_shift = st.poison.map(|p| p.1);
                    s.states = st;
                    s.transforms = t.into_iter().collect();
                    facts
                }
                Err(e) => {
                    println!("906 monster state colours unavailable: {e}");
                    json!({"stateError": e})
                }
            };
            let (vs, ps) = (read(VS_BIN), read(PS_BIN));
            match (vs, ps) {
                (Ok(vs), Ok(ps)) => {
                    // The held-item colour program, translated beside the key-8 body.
                    if held_tint_on() {
                        let (tx, rx) = std::sync::mpsc::channel();
                        let (vs, ps) = (vs.clone(), ps.clone());
                        match std::thread::Builder::new().name("cold key112".into()).spawn(move || {
                            let _ = tx.send(crate::equip::tint::tint_program(&vs, &ps, crate::equip::tint::ITEM_KEY));
                        }) {
                            Ok(_) => s.item_program = Some(rx),
                            Err(e) => s.item_note = format!("WITHHELD (translation thread: {e})"),
                        }
                    } else {
                        s.item_note = "D2R_HELD_TINT=0: held items untinted".into();
                    }
                    let (tx, rx) = std::sync::mpsc::channel();
                    let spawned = std::thread::Builder::new().name("cold key8".into()).spawn(move || {
                        let _ = tx.send(variant_body_program(&vs, &ps));
                    });
                    match spawned {
                        Ok(_) => s.program = Some(rx),
                        Err(e) => s.note = format!("WITHHELD (translation thread: {e})"),
                    }
                }
                (Err(e), _) | (_, Err(e)) => s.note = format!("WITHHELD (shader container: {e})"),
            }
            println!("906 sorccold cold tint: {facts} {}", if s.note.is_empty() { "(key-8 program translating)".to_string() } else { s.note.clone() });
            set_status(json!({"source": facts, "note": s.note}));
            s
        }
        /// Builds the pipeline once the translation finished (lights/samplers of `main`).
        /// When [`cold_ahead_on`] is on, compiles the pipeline on a
        /// worker thread (`variant_body_compile`) instead of blocking the first monster stage on the frame thread,
        /// and attaches lights/samplers (`variant_body_shared`) when it finishes. `D2R_COLD_AHEAD=0`: inline.
        pub fn ready(&mut self, device: &wgpu::Device, main: &StandardPipeline) {
            self.ready_item(device, main);
            if let Some(rx) = &self.compile {
                let got = match rx.try_recv() {
                    Ok(r) => r,
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(e) => Err(format!("compile thread: {e}")),
                };
                self.compile = None;
                self.finish_ready(got.map(|(p, receipt)| (variant_body_shared(p, main), receipt)));
                return;
            }
            let Some(rx) = &self.program else { return };
            let got = match rx.try_recv() {
                Ok(r) => r,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(e) => Err(format!("translation thread: {e}")),
            };
            self.program = None;
            if cold_ahead_on() {
                match got {
                    Ok((program, receipt)) => {
                        let (tx, rx) = std::sync::mpsc::channel();
                        let dev = device.clone();
                        match crate::host_jobs::Builder::new().name("cold pipe".into()).spawn(move || {
                            let _ = tx.send(variant_body_compile(&dev, &program).map(|p| (p, receipt)));
                        }) {
                            Ok(_) => {
                                self.compile = Some(rx);
                                return;
                            }
                            Err(e) => {
                                self.finish_ready(Err(format!("compile thread: {e}")));
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        self.finish_ready(Err(e));
                        return;
                    }
                }
            }
            let r = got.and_then(|(program, receipt)| variant_body_pipeline(device, &program, main).map(|pipeline| (pipeline, receipt)));
            self.finish_ready(r);
        }
        fn finish_ready(&mut self, r: Result<(StandardPipeline, Value), String>) {
            match r {
                Ok((p, receipt)) => {
                    println!("906 sorccold cold tint: key-8 program ready {receipt}");
                    self.pipeline = Some(p);
                    let mut st = STATUS.lock().ok().and_then(|s| s.clone()).unwrap_or(json!({}));
                    st["program"] = receipt;
                    set_status(st);
                }
                Err(e) => {
                    self.note = format!("WITHHELD (key-8 program: {e})");
                    println!("906 sorccold cold tint {}", self.note);
                    let mut st = STATUS.lock().ok().and_then(|s| s.clone()).unwrap_or(json!({}));
                    st["note"] = json!(self.note);
                    set_status(st);
                }
            }
        }
        pub(crate) fn variant_pipeline(&self) -> Option<&StandardPipeline> {
            self.pipeline.as_ref()
        }

        pub(crate) fn variant_skin(&self, device: &wgpu::Device, set: &ActorSet) -> crate::Result<&crate::map_actor::gpuskin::SkinPipeline> {
            let body = self.pipeline.as_ref().ok_or_else(|| crate::Error::Invalid("variant pipeline pending".into()))?;
            let _span = d2r_assets::hitch::span("monster variant skin pipeline");
            let result = self.variant_skin.get_or_init(|| variant_skin_build(device, body, set));
            result.as_ref().map_err(|e| crate::Error::Invalid(e.clone()))
        }

        pub(crate) fn variant_skin_pending(&self) -> bool {
            self.variant_skin_asked && self.variant_skin.get().is_none()
        }

        /// Makes the [`Self::variant_skin`] pipeline on a worker once a kind with actor shaders and the body pipeline are there.
        pub(crate) fn variant_skin_ahead(&mut self, device: &wgpu::Device, set: impl FnOnce() -> Option<std::sync::Arc<ActorSet>>) {
            if self.variant_skin_asked || !cold_ahead_on() {
                return;
            }
            let Some((body, set)) = self.pipeline.as_ref().and_then(|p| Some((p.clone(), set()?))) else { return };
            self.variant_skin_asked = true;
            let (slot, device) = (self.variant_skin.clone(), device.clone());
            let spawned = crate::host_jobs::Builder::new().name("variant skin pipe".into()).spawn(move || {
                let _ = slot.get_or_init(|| variant_skin_build(&device, &body, &set));
            });
            if let Err(e) = spawned {
                println!("906 variant skin worker not started ({e}); the pipeline is made at its first bind");
            }
        }

        pub(crate) fn state_rows(&self, shift: u32) -> Option<&[u8]> {
            self.transforms.get(&shift).map(Vec::as_slice)
        }

        pub(crate) fn note_tint(&mut self, shift: u32) {
            self.tinted_last_frame += 1;
            if Some(shift) == self.poison_shift {
                POISON_TINTED_COW_FRAMES.fetch_add(1, Ordering::Relaxed);
            } else if self.states.cold.is_some_and(|(_, s)| s == shift) || self.states.freeze.is_some_and(|(_, s)| s == shift) {
                TINTED_COW_FRAMES.fetch_add(1, Ordering::Relaxed);
            }
        }

        pub fn begin_frame(&mut self) {
            self.tinted_last_frame = 0;
        }
        /// order3: the colorshift unit `id` draws with this frame ([`colour_look`] on the loaded rows), from
        /// monster's getters (or server-confirmed external unit state flags). Call without holding the unit registry lock.
        pub fn look(&self, id: crate::map_units::UnitId, live: bool) -> Option<u32> {
            use crate::map_external_units as ext;
            use crate::map_monsters as m;
            if ext::external_key(id).is_some() {
                let flags = ext::state_flags_by_id(id);
                let chilled = (flags & ext::EXT_STATE_COLD) != 0;
                let frozen = ((flags & ext::EXT_STATE_FROZEN) != 0).then_some(u64::MAX);
                let poisoned = ((flags & ext::EXT_STATE_POISON) != 0).then_some(u64::MAX);
                return colour_look(&self.states, live, chilled, frozen, poisoned).map(|l| l.1);
            }
            colour_look(&self.states, live, m::chill_now(id).is_some(), m::frozen_now(id), m::poisoned_now(id)).map(|l| l.1)
        }
        /// Stages the tinted draw of one monster sharing `primary`'s posed GPU geometry (key-4 bone
        /// palettes and raw28 buffers, or posed raw20 VBs on the CPU fallback). `look`: the
        /// colorshift of its winning colour state ([`Self::look`]). Returns true when the monster
        /// draws tinted this frame (record `slot` instead of `primary`).
        #[allow(clippy::too_many_arguments)]
        pub fn stage_cow(
            &mut self,
            device: &wgpu::Device,
            up: &mut dyn crate::upload::Write,
            ring: &BankRing,
            set: &ActorSet,
            primary: &ActorGpu,
            views: Option<&Vec<(String, wgpu::TextureView)>>,
            look: Option<u32>,
            slot: &mut Option<ColdCow>,
            donor: Option<&str>,
            windows: &BTreeMap<String, StandardWindow>,
            terrain: &TerrainWindows,
            frame_bank: &[u8],
        ) -> bool {
            let Some(shift) = look else {
                return false;
            };
            self.stage_cow_rows(device, up, ring, set, primary, views, shift, None, slot, donor, windows, terrain, frame_bank)
        }

        /// [`Self::stage_cow`] with explicit composed rows (`rows`: a monster's own custom entry for
        /// a shift above 128, [`custom_shifts`]); None: the transforms.json rows of `shift`.
        #[allow(clippy::too_many_arguments)]
        pub fn stage_cow_rows(
            &mut self,
            device: &wgpu::Device,
            up: &mut dyn crate::upload::Write,
            ring: &BankRing,
            set: &ActorSet,
            primary: &ActorGpu,
            views: Option<&Vec<(String, wgpu::TextureView)>>,
            shift: u32,
            rows: Option<&[u8]>,
            slot: &mut Option<ColdCow>,
            donor: Option<&str>,
            windows: &BTreeMap<String, StandardWindow>,
            terrain: &TerrainWindows,
            frame_bank: &[u8],
        ) -> bool {
            let transforms = rows.or_else(|| self.transforms.get(&shift).map(|v| v.as_slice()));
            let (Some(pipeline), Some(transforms), Some(views), Some(donor)) = (&self.pipeline, transforms, views, donor) else {
                CHILLED_UNTINTED_FRAMES.fetch_add(1, Ordering::Relaxed);
                return false;
            };
            let r = (|| -> std::result::Result<(), String> {
                let e = |x: crate::Error| format!("{x:?}");
                let skin4 = primary.is_skin4();
                if slot.as_ref().is_none_or(|c| c.donor != donor || c.skin4 != skin4) {
                    let (_, images) = donor_inputs(donor, windows, terrain).map_err(e)?;
                    let label = if skin4 {
                        "monster status tint key 4 (original vs_models_v-4 + ps_models_p-8)"
                    } else {
                        "monster status tint raw20 (original vs_models_v-0 + ps_models_p-8)"
                    };
                    let gpu = crate::map_actor::gpuskin::bind_variant_shared(
                        device,
                        pipeline,
                        ring,
                        set,
                        primary,
                        frame_bank,
                        &images,
                        views,
                        &[],
                        None,
                        label,
                    )
                    .map_err(e)?;
                    *slot = Some(ColdCow { gpu, donor: donor.to_string(), skin4, last_r16: None });
                }
                let c = slot.as_mut().ok_or("cold cow")?;
                let r16 = patched_root16_from_bank(frame_bank, transforms)?;
                if root16_needs_write(&mut c.last_r16, &r16, crate::shared_bank::donor_roots_on()) {
                    c.gpu.write_root16_slice_via(up, &r16).map_err(e)?;
                }
                Ok(())
            })();
            match r {
                Ok(()) => {
                    self.note_tint(shift);
                    true
                }
                Err(x) => {
                    if self.errors < 8 {
                        println!("906 sorccold cold tint: cow not tinted this frame ({x})");
                    }
                    self.errors += 1;
                    *slot = None;
                    CHILLED_UNTINTED_FRAMES.fetch_add(1, Ordering::Relaxed);
                    false
                }
            }
        }
        pub fn receipt(&self) -> Value {
            json!({"ready": self.pipeline.is_some(), "note": self.note, "errors": self.errors, "tintedLastFrame": self.tinted_last_frame,
                "heldItems": {"ready": self.item_pipeline.is_some(), "note": self.item_note}})
        }

        /// Advances the held-item program (translate, then compile on a thread, then share `main`'s lights
        /// and samplers), non-blocking.
        fn ready_item(&mut self, device: &wgpu::Device, main: &StandardPipeline) {
            if let Some(rx) = &self.item_compile {
                match rx.try_recv() {
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    got => {
                        self.item_compile = None;
                        match got.map_err(|e| format!("compile thread: {e}")).and_then(|r| r) {
                            Ok(p) => {
                                self.item_pipeline = Some(variant_body_shared(p, main));
                                println!("906 sorccold held-item colour: key-112 program ready (pf_d)");
                            }
                            Err(e) => {
                                self.item_note = format!("WITHHELD ({e})");
                                println!("906 sorccold held-item colour {}", self.item_note);
                            }
                        }
                    }
                }
                return;
            }
            let Some(rx) = &self.item_program else { return };
            let got = match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                got => got.map_err(|e| format!("translation thread: {e}")).and_then(|r| r),
            };
            self.item_program = None;
            match got {
                Ok((program, _)) => {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let dev = device.clone();
                    match crate::host_jobs::Builder::new().name("cold key112 pipe".into()).spawn(move || {
                        let _ = tx.send(variant_body_compile(&dev, &program));
                    }) {
                        Ok(_) => self.item_compile = Some(rx),
                        Err(e) => self.item_note = format!("WITHHELD (compile thread: {e})"),
                    }
                }
                Err(e) => {
                    self.item_note = format!("WITHHELD ({e})");
                    println!("906 sorccold held-item colour {}", self.item_note);
                }
            }
        }

        /// The held-item colour pipeline (key 112) once ready.
        pub fn item_pipeline(&self) -> Option<&StandardPipeline> {
            self.item_pipeline.as_ref()
        }

        /// The item CB2 (0x150 bytes) a monster's held items take under its colour shift `shift`: the body's
        /// transforms.json rows in all three channels and the mask floor 1.0 (the item's own colour is replaced). None
        /// above 128 (held items are never tinted there) or without the row. SOURCE STATIC:
        /// the monster's UnitAttachmentComponent weapon and shield entities take the same
        /// selector as its body (`cs <= 128 ? cs : 0`); the composer writes the rows and the floor for every entity.
        pub fn held_cb2(&self, shift: u32) -> Option<Vec<u8>> {
            let rows = self.transforms.get(&shift).filter(|_| shift <= 128)?;
            let mut cb2 = vec![0u8; 0x150];
            cb2[..TRANSFORMS_BYTES].copy_from_slice(rows);
            cb2[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].copy_from_slice(&1f32.to_le_bytes());
            Some(cb2)
        }
    }
    impl ColdCow {
        /// True when this status-tinted draw shares key-4 GPU-skinned bone palettes with the primary body.
        pub fn is_skin4(&self) -> bool {
            self.skin4
        }
        pub fn record(&self, pass: &mut wgpu::RenderPass<'_>, offset: u32) {
            self.gpu.record(pass, offset);
        }
        /// Root 0 at `root0`, the other roots at `offset` (shared frame bank).
        pub fn record_split(&self, pass: &mut wgpu::RenderPass<'_>, root0: u32, offset: u32) {
            self.gpu.record_split(pass, root0, offset);
        }
        /// [`Self::record`] / [`Self::record_split`] without the draws (mesh, first index)
        /// the unit's appearance mask hides (map_cows::appearance); `root0` None records with `offset`.
        pub fn record_except(&self, pass: &mut wgpu::RenderPass<'_>, root0: Option<u32>, offset: u32, skip: &[(usize, u32)]) {
            match root0 {
                Some(r0) => self.gpu.record_split_except(pass, r0, offset, skip),
                None => self.gpu.record_except(pass, offset, skip),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const STATES: &str = "state\tid\tgroup\tcolorpri\tcolorshift\tlight-r\nfreeze\t1\t\t100\t108\t150\npoison\t2\t\t95\t104\t128\ncold\t11\t\t100\t108\t150\nshatter\t12\t\t\t\t\n";

    /// order3: the highest colorpri among the active colour states wins; poison and cold go at death, freeze stays.
    #[test]
    fn colour_look_picks_the_highest_priority_state() {
        let st = ColourStates::parse(STATES).unwrap();
        assert_eq!((st.freeze, st.poison, st.cold), (Some((100, 108)), Some((95, 104)), Some((100, 108))));
        assert_eq!(colour_look(&st, true, false, None, None), None);
        assert_eq!(colour_look(&st, true, false, None, Some(9)), Some(("poison", 104)));
        assert_eq!(colour_look(&st, true, true, None, Some(9)), Some(("cold", 108)), "cold 100 > poison 95");
        assert_eq!(colour_look(&st, true, false, Some(9), Some(9)), Some(("freeze", 108)), "freeze 100 > poison 95");
        assert_eq!(colour_look(&st, false, false, None, Some(9)), None, "a poisoned corpse loses the look");
        assert_eq!(colour_look(&st, false, true, Some(u64::MAX), Some(9)), Some(("freeze", 108)), "died frozen");
        // A row without a colour shift never draws.
        let none = ColourStates { poison: None, ..st.clone() };
        assert_eq!(colour_look(&none, true, false, None, Some(9)), None);
        // The old cold rule is the same as the pick without poison.
        for (live, chilled, frozen) in [(true, true, None), (true, false, Some(5)), (false, true, None), (false, false, Some(u64::MAX)), (true, false, None)] {
            assert_eq!(cold_look(live, chilled, frozen), colour_look(&st, live, chilled, frozen, None).is_some());
        }
    }

    /// order3 (root, FROM-monster-poison-look): a monster poisoned through monster's `poison_unit`
    /// draws with states.txt `poison` (colorshift 104) while `poisoned_now` holds; freeze wins over it; the state
    /// and the look go at death. On the shared unit registry (only this test's own units are read).
    #[test]
    fn poisoned_monster_draws_the_poison_shift_until_death() {
        use crate::map_monsters::{frozen_now, poison_unit, poisoned_now};
        use crate::map_units::{UnitKind, damage, unit, with_units};
        let st = ColourStates::parse(STATES).unwrap();
        let look = |id| colour_look(&st, unit(id).is_some_and(|u| u.live()), false, frozen_now(id), poisoned_now(id)).map(|l| l.1);
        let (a, b) = with_units(|r| {
            let k = r.add_kind(UnitKind::hell_bovine());
            (r.spawn(k, [9001.0, 0.0, 9001.0], 0.0), r.spawn(k, [9011.0, 0.0, 9001.0], 0.0))
        });
        assert_eq!(look(a), None);
        assert!(poison_unit(a, 64, 250, "Poison Nova"));
        assert!(poisoned_now(a).is_some());
        assert_eq!(look(a), Some(104));
        assert!(with_units(|r| r.freeze(a, 51)));
        assert_eq!(look(a), Some(108), "freeze colorpri 100 > poison 95");
        // Killed while frozen and poisoned: poison goes (no monstaydeath), the freeze stays (monstaydeath 1).
        let hp = unit(a).unwrap().hp;
        damage(a, hp + 1, "Poison Nova", None);
        assert_eq!(poisoned_now(a), None);
        assert_eq!(look(a), Some(108));
        // Killed while only poisoned: no look on the corpse.
        assert!(poison_unit(b, 64, 250, "Poison Nova"));
        assert_eq!(look(b), Some(104));
        let hp = unit(b).unwrap().hp;
        damage(b, hp + 1, "Poison Nova", None);
        assert_eq!(look(b), None);
    }

    /// order3: the installed poison row and its transform (the same packing as the cold row).
    #[cfg(feature = "map-shadow")]
    #[test]
    fn installed_poison_row_and_transform() {
        let g = d2r_assets::gamefiles::require();
        let rd = |p: &str| g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0));
        let states = String::from_utf8_lossy(&rd(STATES_TXT)).into_owned();
        let st = ColourStates::parse(&states).unwrap();
        assert_eq!(st.poison, Some((95, 104)));
        assert_eq!((st.freeze, st.cold), (Some((100, 108)), Some((100, 108))));
        let (block, name) = transform_block(&rd(TRANSFORMS_JSON), 104).unwrap();
        assert_eq!(block.len(), BLOCK_BYTES);
        let f: Vec<f32> = block.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        eprintln!("poison transform index 103 {name}: colorAdjustment {:?} colorTint {:?}", &f[0..4], &f[20..24]);
        assert_ne!(transform_block(&rd(TRANSFORMS_JSON), 108).unwrap().0, block, "poison and cold differ");
    }

    #[test]
    fn state_transform_block_softens_poison_without_changing_cold_or_red() {
        let mut list = vec![];
        let v4 = |x: f32, y: f32, z: f32, w: f32| json!({"x": x, "y": y, "z": z, "w": w});
        for i in 0..128 {
            let mut r = json!({"name": format!("T{i}")});
            for f in TRANSFORM_FIELDS {
                r[f] = v4(0., 0., 0., 0.);
            }
            if i == 72 {
                r["name"] = json!("ColorTransform_072");
                r["colorAdjustment"] = v4(0., -1., -0.64, 1.0);
                r["colorTint"] = v4(0., 0., 0., 0.1137255);
            } else if i == 99 {
                r["name"] = json!("ColorTransform_099");
                r["colorAdjustment"] = v4(0., 1., 0., 0.62);
                r["colorTint"] = v4(1., 0., 0., 1.0);
            } else if i == 103 {
                r["name"] = json!("ColorTransform_Poison");
                r["colorAdjustment"] = v4(0., -0.5, -0.25, 0.3);
                r["colorTint"] = v4(0.07450981, 0.9294118, 0., 1.0);
            } else if i == 107 {
                r["name"] = json!("ColorTransform_ColdFrozen");
                r["colorAdjustment"] = v4(0., -1., 0.03, 0.3);
                r["colorTint"] = v4(0., 0.03137255, 1., 1.0);
            }
            list.push(r);
        }
        let tj = serde_json::to_vec(&json!({"transforms": list})).unwrap();

        let (raw_p, _) = transform_block(&tj, 104).unwrap();
        let (tuned_p, name) = state_transform_block(&tj, 104).unwrap();
        assert_eq!(name, "ColorTransform_Poison");
        assert_ne!(raw_p, tuned_p);
        let fp: Vec<f32> = tuned_p.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(&fp[0..4], &[0., -0.5, -0.15, 0.85]);
        assert_eq!(&fp[20..24], &[0.07450981, 0.9294118, 0., 0.80]);

        for unchanged in [73u32, 100, 108] {
            assert_eq!(
                state_transform_block(&tj, unchanged).unwrap().0,
                transform_block(&tj, unchanged).unwrap().0,
                "shift {unchanged} stays unchanged",
            );
        }
    }

    #[test]
    fn state_colour_reads_the_cold_row() {
        assert_eq!(state_colour(STATES, "cold").unwrap(), Some((100, 108)));
        assert_eq!(state_colour(STATES, "poison").unwrap(), Some((95, 104)));
        assert_eq!(state_colour(STATES, "shatter").unwrap(), None);
        assert_eq!(state_colour(STATES, "nosuch").unwrap(), None);
    }

    fn transforms(n: usize) -> Vec<u8> {
        let v4 = |x: f32, y: f32, z: f32, w: f32| json!({"x": x, "y": y, "z": z, "w": w});
        let mut list = vec![];
        for i in 0..n {
            let mut r = json!({"name": format!("T{i}")});
            for f in TRANSFORM_FIELDS {
                r[f] = v4(0., 0., 0., 0.);
            }
            if i == 107 {
                r["name"] = json!("ColorTransform_ColdFrozen");
                r["colorAdjustment"] = v4(0., -1., 0.03, 0.3);
                r["colorTint"] = v4(0., 0.03137255, 1., 1.);
            }
            list.push(r);
        }
        serde_json::to_vec(&json!({"transforms": list})).unwrap()
    }

    /// The one-based selector and the packed field order give fallen's composed record
    /// (status-108-composed.bin: adjust at floats 0..3, zeros, tint at floats 20..23; x3; mask 1.0 at 0x148).
    #[test]
    fn colorshift_108_packs_cold_frozen_three_times_with_mask_floor() {
        let (block, name) = transform_block(&transforms(128), 108).unwrap();
        assert_eq!(name, "ColorTransform_ColdFrozen");
        let f: Vec<f32> = block.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(&f[0..4], &[0., -1., 0.03, 0.3]);
        assert!(f[4..20].iter().all(|x| *x == 0.));
        assert_eq!(&f[20..24], &[0., 0.03137255, 1., 1.]);
        let t = composed(&block).unwrap();
        assert_eq!(t.len(), 0x120);
        let mut bank = vec![0u8; 28 * 1536];
        apply_root16(&mut bank, &t).unwrap();
        let r16 = 16 * 1536;
        for ch in 0..3 {
            assert_eq!(&bank[r16 + ch * 96..r16 + ch * 96 + 96], block.as_slice());
        }
        assert_eq!(f32::from_le_bytes(bank[r16 + 0x148..r16 + 0x14c].try_into().unwrap()), 1.0);
        // Only rows 0..17 and CB2[20].z change.
        assert!(bank[r16 + 0x120..r16 + 0x148].iter().all(|b| *b == 0) && bank[r16 + 0x14c..].iter().all(|b| *b == 0) && bank[..r16].iter().all(|b| *b == 0));
        assert!(transform_block(&transforms(100), 108).is_err());
        assert!(transform_block(&transforms(128), 0).is_err());
    }

    /// With the original composed record (fallen bounded execution, a capture outside git under `D2R_ROOT`), our
    /// packing of the installed transform equals its first 0x120 bytes and its mask floor.
    #[test]
    #[ignore = "reads the fallen composed record capture outside git (D2R_ROOT)"]
    fn matches_fallen_composed_record_when_present() {
        let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        let composed = std::fs::read(root.join("artifacts/fallen-monster153/private-status01/status-108-composed.bin")).unwrap();
        let tj = d2r_assets::gamefiles::require().read_io("data/hd/global/palette/transforms.json").unwrap();
        let (block, _) = transform_block(&tj, 108).unwrap();
        assert_eq!(&composed[..0x120], super::composed(&block).unwrap().as_slice());
        assert_eq!(&composed[0x148..0x14c], &1f32.to_le_bytes());
    }

    /// Installed game (GameFiles): the cold row and transform read as the wiki states, and the key-8
    /// pair translates under the map authority and reads CB2 (group 1 binding 2) and t13.
    #[cfg(feature = "map-shadow")]
    #[test]
    fn installed_cold_row_transform_and_key8_program() {
        let g = d2r_assets::gamefiles::require();
        let rd = |p: &str| g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0));
        let states = String::from_utf8_lossy(&rd(STATES_TXT)).into_owned();
        assert_eq!(state_colour(&states, "cold").unwrap(), Some((100, 108)));
        // The freeze state (row 1) has the same colour priority and shift: one transform row for both.
        assert_eq!(state_colour(&states, "freeze").unwrap(), Some((100, 108)));
        let (block, name) = transform_block(&rd(TRANSFORMS_JSON), 108).unwrap();
        assert_eq!(name, "ColorTransform_ColdFrozen");
        let f: Vec<f32> = block.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        assert_eq!(&f[0..4], &[0., -1., 0.03, 0.3]);
        assert_eq!(&f[20..24], &[0., 0.03137255, 1., 1.]);
        let (p, receipt) = variant_body_program(&rd(VS_BIN), &rd(PS_BIN)).unwrap();
        println!("key8 {receipt}");
        assert!(p.fragment.bindings.iter().any(|r| r.group == 1 && r.binding == 2), "PS reads CB2");
        assert!(p.fragment.bindings.iter().any(|r| r.group == 1 && r.binding == 45), "PS reads t13");
        assert!(!p.fragment.bindings.iter().any(|r| r.group == 1 && (r.binding == 67 || r.binding == 73)), "no t35 / t41");
    }

    #[test]
    fn patched_root16_from_bank_matches_apply_root16_and_skips_unchanged_writes() {
        let tj = transforms(128);
        let (cold_block, _) = transform_block(&tj, 108).unwrap();
        let cold_t = composed(&cold_block).unwrap();
        let mut poison_block = cold_block.clone();
        poison_block[0] ^= 0x55;
        let poison_t = composed(&poison_block).unwrap();

        let mut frame_bank = vec![0u8; 28 * 1536];
        let r16_off = 16 * 1536;
        for (i, b) in frame_bank[r16_off..r16_off + 1536].iter_mut().enumerate() {
            *b = ((i * 31 + 7) & 0xFF) as u8;
        }
        let mut full = frame_bank.clone();
        apply_root16(&mut full, &cold_t).unwrap();

        let sliced = patched_root16_from_bank(&frame_bank, &cold_t).unwrap();
        assert_eq!(&sliced[..], &full[r16_off..r16_off + 1536]);
        assert_eq!(&sliced[..TRANSFORMS_BYTES], cold_t.as_slice());
        assert_eq!(f32::from_le_bytes(sliced[MASK_FLOOR_AT..MASK_FLOOR_AT + 4].try_into().unwrap()), 1.0);
        // Ambient / character adjustment / flags bytes outside the transform block and mask floor stay intact.
        assert_eq!(&sliced[TRANSFORMS_BYTES..MASK_FLOOR_AT], &frame_bank[r16_off + TRANSFORMS_BYTES..r16_off + MASK_FLOOR_AT]);
        assert_eq!(&sliced[MASK_FLOOR_AT + 4..], &frame_bank[r16_off + MASK_FLOOR_AT + 4..r16_off + 1536]);

        // Dirty-skip contract for the 1,536-byte tinted root16 slice.
        let mut last = None;
        assert!(root16_needs_write(&mut last, &sliced, true), "first frame must upload");
        assert!(!root16_needs_write(&mut last, &sliced, true), "identical frame skips upload");
        assert!(root16_needs_write(&mut last, &sliced, false), "forced upload mode still writes");

        let poison_sliced = patched_root16_from_bank(&frame_bank, &poison_t).unwrap();
        assert!(root16_needs_write(&mut last, &poison_sliced, true), "status shift change uploads");
        assert!(!root16_needs_write(&mut last, &poison_sliced, true));

        // Ambient lighting change outside 0..0x120 also triggers upload.
        frame_bank[r16_off + 0x200] ^= 0xFF;
        let relit = patched_root16_from_bank(&frame_bank, &poison_t).unwrap();
        assert!(root16_needs_write(&mut last, &relit, true));

        // Bounds errors are rejected cleanly.
        assert!(patched_root16_from_bank(&frame_bank[..100], &cold_t).is_err());
        assert!(apply_root16_slice(&mut [0u8; 512], &cold_t).is_err());
        assert!(apply_root16_slice(&mut [0u8; 1536], &cold_t[..16]).is_err());
    }

    #[cfg(feature = "map-shadow")]
    #[test]
    fn installed_key4_vertex_links_to_status_tint_pixel_shaders() {
        let g = d2r_assets::gamefiles::require();
        let rd = |p: &str| g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0));
        let files: Vec<(String, std::sync::Arc<[u8]>, &'static str)> = crate::map_hair::HAIR_SHADER_FILES
            .iter()
            .map(|&p| (p.to_string(), std::sync::Arc::from(rd(p)), "installed"))
            .collect();
        let hair = crate::map_hair::HairShaders { files };
        let vs4 = crate::map_actor::gpuskin::key4_stage(&hair, &wgpu::Limits::default()).unwrap();
        assert!(vs4.bindings.iter().any(|r| r.group == 0 && r.binding == 2), "key-4 VS reads CB2 bone palette");

        let (vs_bin, ps_bin) = (rd(VS_BIN), rd(PS_BIN));
        let (key8, _) = variant_body_program(&vs_bin, &ps_bin).unwrap();
        let missing8 = crate::map_actor::gpuskin::unmatched_fragment_inputs(&vs4, &key8.fragment);
        assert!(missing8.is_empty(), "vs_models_v#4 outputs must cover ps_models_p#8 inputs: {missing8:?}");

        let (key104, _) = crate::equip::tint::tint_program(&vs_bin, &ps_bin, crate::equip::tint::BODY_KEY).unwrap();
        let missing104 = crate::map_actor::gpuskin::unmatched_fragment_inputs(&vs4, &key104.fragment);
        assert!(missing104.is_empty(), "vs_models_v#4 outputs must cover ps_models_p#104 inputs: {missing104:?}");
        assert!(key104.fragment.bindings.iter().any(|r| r.group == 1 && r.binding == 2), "key-104 PS reads CB2");
        assert!(key104.fragment.bindings.iter().any(|r| r.group == 1 && r.binding == 45), "key-104 PS reads t13");
    }

    /// 36 (user, zip -21: "glacial spike does not freeze monsters or gives them blue
    /// tint"): a Glacial Spike hit freezes a normal monster for the table length and shows the frozen look.
    /// Installed tables (GameFiles): skills.txt `Glacial Spike` (aurarangecalc radius, auralencalc freeze length at
    /// level 1, Blizzard counted at level 1 as in the viewer), missiles.txt `glacialspike` (pSrvHitFunc 13, sHitPar1 /
    /// 2, EType frze), monstats.txt `hellbovine` (coldeffect, ResCo, minHP), difficultylevels.txt Normal, states.txt
    /// `freeze` / `cold`. The route is the viewer's: collide's unit flight (spike contact + SrvHit13 area damage on
    /// the monster registry) -> freeze ring -> monster's pump `freeze_hits` -> registry `freeze` ->
    /// `frozen_until` -> [`cold_look`]. Then the thaw (look off, AI waits aidel) and a death while frozen (look
    /// stays).
    #[cfg(all(feature = "map-shadow", feature = "map-particles"))]
    #[test]
    fn installed_glacial_spike_hit_freezes_a_cow_for_the_table_length_with_the_frozen_look() {
        use crate::map_particles::hitend as h;
        use crate::map_units::{UnitKind, UnitRegistry};
        use d2r_game::missile_unit_hit as m;
        use d2r_game::skills::Tsv;
        use std::sync::Arc;
        let g = d2r_assets::gamefiles::require();
        let rd = |p: &str| g.read(p).unwrap_or_else(|e| panic!("{p}: {}", e.0));
        let skills = Tsv::parse(&rd(crate::map_particles::cast::SKILLS_TXT));
        let missiles = Tsv::parse(&rd(crate::map_particles::cast::MISSILES_TXT));
        let monstats = rd("data/global/excel/monstats.txt");
        let dl = rd("data/global/excel/difficultylevels.txt");
        let int = |t: &Tsv, r: &[String], c: &str| t.get(r, c).trim().parse::<i32>().unwrap_or(0);
        // The table values (the plan noting of cast, at the viewer's level 1).
        let s = skills.rows.iter().find(|r| skills.get(r, "skill") == "Glacial Spike").expect("skills.txt Glacial Spike");
        let skill_id = int(&skills, s, "*Id") as u32;
        assert_eq!(skill_id, 55);
        let params: [i32; 8] = std::array::from_fn(|k| int(&skills, s, &format!("Param{}", k + 1)));
        let mr = missiles.rows.iter().find(|r| missiles.get(r, "Missile") == "glacialspike").expect("missiles.txt glacialspike");
        assert_eq!((int(&missiles, mr, "pSrvHitFunc"), missiles.get(mr, "EType")), (13, "frze"));
        let radius = m::srv_hit_area_radius(int(&missiles, mr, "sHitPar1"), skills.get(s, "aurarangecalc"), &params, 1);
        let length = m::srv_hit13_length(int(&missiles, mr, "sHitPar2"), m::eval_skill_calc(skills.get(s, "auralencalc"), &params, 1, &|_| Some(1)));
        assert_eq!((radius.clone(), length.clone()), (Ok(4), Ok(51)), "radius ln12 = Param1 4; length ln34 * (100 + 1 * par7 3) / 100 = 50 * 103 / 100");
        h::note_area_radius(skill_id, radius);
        h::note_area_length(skill_id, h::AreaLength { freeze: true, length });
        let tables = h::ColdTables::parse(&monstats, &dl).unwrap();
        let cow = tables.targets.get("hellbovine").cloned().expect("monstats hellbovine");
        assert!(cow.cold_effect < 0 && !cow.boss, "a normal, freezable monster: {cow:?}");
        let want = m::freeze_outcome(m::length_after_cold_resist(51, cow.res_cold), &cow, tables.freeze_div, tables.cold_div);
        assert_eq!(want, m::ColdOutcome::Freeze { frames: 51 }, "Normal: ResCo empty, MonsterFreezeDivisor 1");
        h::note_cold_tables(Ok(tables));
        // A living cow with its table hit points (minHP), 15 cells east of the caster.
        let ms = Tsv::parse(&monstats);
        let row = ms.rows.iter().find(|r| ms.get(r, "Id") == "hellbovine").unwrap();
        let mut kind = UnitKind::hell_bovine();
        kind.hp_range = [int(&ms, row, "minHP"); 2];
        assert!(kind.hp_range[0] > 1);
        let mut reg = UnitRegistry::new();
        let k = reg.add_kind(kind);
        let id = reg.spawn(k, [41.0, 0.0, 11.0], 0.0);
        let mut cursor = 0;
        let _ = crate::map_monsters::freeze_hits(&mut cursor);
        let n = 64usize;
        let mut b = b"BMCOL151".to_vec();
        b.extend((n as u32).to_le_bytes());
        b.extend((n as u32).to_le_bytes());
        b.extend(vec![0u8; n * n]);
        b.extend(vec![1u8; n * n]);
        let grid = Arc::new(d2r_game::walkability::CollisionGrid::from_bmcol(&b).unwrap());
        let spike = d2r_game::missile_collision::MissileRow::find(&missiles, "glacialspike").unwrap();
        let mut f = h::UnitFlight::straight(Arc::new(spike), grid, [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Glacial Spike 1153", skill_id);
        let strikes = f.advance(10.0, 0, &mut reg, &|_| [0.0; 3]);
        assert!(f.done);
        let area: Vec<_> = strikes.iter().filter(|s| s.area && s.unit as u64 == id).map(|s| s.cold.clone()).collect();
        assert_eq!(area, vec![Some(m::ColdOutcome::Freeze { frames: 51 })], "{strikes:?}");
        assert!(reg.unit(id).unwrap().live(), "one damage point does not kill {} hp", reg.unit(id).unwrap().hp_max);
        // monster's pump reads the ring (other tests share it: this unit's hits of this flight).
        let hits: Vec<_> = crate::map_monsters::freeze_hits(&mut cursor).into_iter().filter(|h| h.0 == id).collect();
        assert!(hits.contains(&(id, 51)), "{hits:?}");
        let mut cursor2 = 0;
        let ev = h::freeze_events_since(&mut cursor2).into_iter().filter(|e| e.skill == "Glacial Spike 1153").count();
        assert_eq!(ev, 1);
        assert!(reg.freeze(id, 51));
        let start = reg.frame;
        assert_eq!(reg.frozen_until(id), Some(start + 51), "frozen for the table length");
        assert!(cold_look(true, false, reg.frozen_until(id)), "frozen look on");
        // The frozen look is the cold row: freeze and cold share the colour shift.
        let states = String::from_utf8_lossy(&rd(STATES_TXT)).into_owned();
        assert_eq!(state_colour(&states, "freeze").unwrap(), state_colour(&states, "cold").unwrap());
        reg.step_frames(50.0 / 25.0);
        assert_eq!(reg.frame, start + 50);
        assert!(reg.is_frozen(id) && cold_look(true, false, reg.frozen_until(id)));
        reg.step_frames(1.0 / 25.0 + 1e-4);
        assert_eq!(reg.frozen_until(id), None, "thawed at frame + 51");
        assert!(!cold_look(true, false, reg.frozen_until(id)), "normal colours after the thaw");
        assert!(reg.ai_waiting(id), "aidel after the thaw");
        // Death while frozen: the corpse keeps the state and the look (monstaydeath 1).
        assert!(reg.freeze(id, 51));
        let hp = reg.unit(id).unwrap().hp;
        reg.damage(id, hp + 1, "Glacial Spike 1153", Some("glacialspike"));
        assert!(!reg.unit(id).unwrap().live());
        assert_eq!(reg.frozen_until(id), Some(u64::MAX));
        assert!(cold_look(false, false, reg.frozen_until(id)));
        assert!(!cold_look(false, true, None), "a chilled corpse loses the chill look (cold: no monstaydeath)");
    }

    /// order3: Chilling Armor's returned bolt (SKILLS_EventFunc01_ChillingArmor): a hit by a missile with
    /// missiles.txt `ReturnFire` 1 creates skills.txt `srvmissilea` `chillingarmorbolt` aimed at the missile's owner;
    /// the bolt's row (`Skill` Chilling Armor) carries the skill's cold length, so on the viewer's unit flight it
    /// chills the attacker for ELen 100 at level 1 (after ResCo and MonsterColdDivisor). Installed tables; the
    /// viewer has no ranged monster, so this is the only place the bolt flies.
    #[cfg(all(feature = "map-shadow", feature = "map-particles"))]
    #[test]
    fn installed_chilling_armor_bolt_returns_and_chills_the_ranged_attacker() {
        use crate::map_particles::castapi::state::{return_bolt_plan, returns_fire};
        use crate::map_particles::hitend as h;
        use crate::map_units::{UnitKind, UnitRegistry};
        use d2r_game::missile_unit_hit as m;
        use d2r_game::skills::Tsv;
        use std::sync::Arc;
        let g = d2r_assets::gamefiles::require();
        let read = |p: &str| g.read(p).map_err(|e| format!("{p}: {}", e.0));
        let rd = |p: &str| read(p).unwrap();
        let skills_txt = rd(crate::map_particles::cast::SKILLS_TXT);
        let missiles_txt = rd(crate::map_particles::cast::MISSILES_TXT);
        let missiles = Tsv::parse(&missiles_txt);
        // The trigger rule: an arrow returns fire, the bolt itself does not.
        assert_eq!(returns_fire(&missiles, "arrow"), Ok(true));
        assert_eq!(returns_fire(&missiles, "chillingarmorbolt"), Ok(false));
        // The plan from the skills row.
        let rows = crate::map_particles::cast::tsv_rows(&skills_txt);
        let s = rows.iter().find(|r| r.get("skill").is_some_and(|v| v == "Chilling Armor")).expect("skills.txt Chilling Armor");
        let plan = return_bolt_plan(&read, s).unwrap().expect("eventfunc 1");
        assert_eq!((plan.event.as_str(), plan.missile.as_str(), plan.row.skill.as_str()), ("hitbymissile", "chillingarmorbolt", "Chilling Armor"));
        // The cold columns as the viewer notes them (level 1, other skills 0).
        let skills = Tsv::parse(&skills_txt);
        let cold = m::skill_cold_table(&skills, 1, &|_| Some(0));
        assert_eq!(cold.get("chilling armor").map(|c| (c.etype.as_str(), c.length.clone())), Some(("cold", Ok(100))), "ELen 100 at level 1");
        h::note_skill_cold(Ok(cold), Some(Tsv::parse(&missiles_txt)));
        let monstats = rd("data/global/excel/monstats.txt");
        let tables = h::ColdTables::parse(&monstats, &rd("data/global/excel/difficultylevels.txt")).unwrap();
        let cow = tables.targets.get("hellbovine").cloned().unwrap();
        let want = m::cold_outcome(m::length_after_cold_resist(100, cow.res_cold), &cow, tables.cold_div);
        assert!(matches!(want, m::ColdOutcome::Cold { .. }), "{want:?}");
        h::note_cold_tables(Ok(tables));
        // The attacker 15 cells east of the Sorceress; the bolt flies from her toward it.
        let ms = Tsv::parse(&monstats);
        let row = ms.rows.iter().find(|r| ms.get(r, "Id") == "hellbovine").unwrap();
        let mut kind = UnitKind::hell_bovine();
        kind.hp_range = [ms.get(row, "minHP").trim().parse().unwrap(); 2];
        let mut reg = UnitRegistry::new();
        // The bolt's chill goes into the process-wide chill registry (keyed by unit id) and the test clock never ends
        // it: an id no other test spawns, or the chill slows unit 1 of every later monster sim in this process.
        reg.start_ids_at(1_153_001);
        let k = reg.add_kind(kind);
        let id = reg.spawn(k, [26.0, 0.0, 11.0], 0.0);
        let n = 64usize;
        let mut b = b"BMCOL151".to_vec();
        b.extend((n as u32).to_le_bytes());
        b.extend((n as u32).to_le_bytes());
        b.extend(vec![0u8; n * n]);
        b.extend(vec![1u8; n * n]);
        let grid = Arc::new(d2r_game::walkability::CollisionGrid::from_bmcol(&b).unwrap());
        let mut f = h::UnitFlight::straight(Arc::new(plan.row.clone()), grid, [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], "Chilling Armor 1153", 60);
        let strikes = f.advance(3.0, 0, &mut reg, &|_| [0.0; 3]);
        let on: Vec<_> = strikes.iter().filter(|s| s.unit as u64 == id).collect();
        assert!(!on.is_empty(), "the bolt reaches the attacker: {strikes:?}");
        assert!(on.iter().any(|s| s.cold.as_ref() == Some(&want)), "{on:?}");
        assert!(on.iter().any(|s| s.removed), "CollideKill 1");
        eprintln!("Chilling Armor bolt: {} strike(s) on the attacker, cold {want:?}", on.len());
    }
}

/// CPU pre-check of a GPU hold walk (root 2026-11-21 09:45): the script's walk on the plan's collision map
/// spawns cows that reach the character and attack in melee after each armour cast. Inputs by env:
/// `D2R_HOLD_PGM` (a run's `collision.pgm`), `D2R_HOLD_SCRIPT` (the walk script JSON),
/// `D2R_HOLD_START` ("x,z" HD), `D2R_HOLD_CASTS` ("8.0,16.5" s). HOST APPROXIMATIONS (not the
/// viewer): the screen-bound visibility test is replaced by a distance ring (checked at several radii),
/// walk legs are straight lines at the host run speed, pgm 255 / 160 = open, 96 = wall, 0 = no room.
#[cfg(test)]
mod hold_walk_tests {
    use crate::map_monsters::{Frame, MonsterSim, SpawnRules};
    use crate::map_units::{UnitEventKind, UnitKind, with_units};
    use d2r_game::path::{PathGrid, mask};

    struct Pgm {
        w: i32,
        h: i32,
        px: Vec<u8>,
    }
    impl PathGrid for Pgm {
        fn mask(&self, c: [i32; 2]) -> u16 {
            if c[0] < 0 || c[1] < 0 || c[0] >= self.w || c[1] >= self.h {
                return mask::BLANK | mask::WALL;
            }
            match self.px[(c[1] * self.w + c[0]) as usize] {
                0 => mask::BLANK | mask::WALL,
                96 => mask::WALL,
                _ => 0,
            }
        }
    }
    fn pgm(path: &str) -> Pgm {
        let b = std::fs::read(path).expect("pgm");
        let mut it = b.split(|c| *c == b'\n');
        assert_eq!(it.next(), Some(&b"P5"[..]));
        let dims = it.next().unwrap();
        let wh: Vec<i32> = std::str::from_utf8(dims).unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
        // header = "P5", "<w> <h>", "<max>", each ending in a newline (order8 fix: the former sum read 3 bytes early, a 3-cell x shift).
        let head = 3 + dims.len() + 1 + it.next().unwrap().len() + 1;
        assert_eq!(b.len() - head, (wh[0] * wh[1]) as usize, "pgm body size");
        Pgm { w: wh[0], h: wh[1], px: b[head..].to_vec() }
    }

    #[test]
    #[ignore = "needs D2R_HOLD_PGM / D2R_HOLD_SCRIPT (a run's collision map and the hold script)"]
    fn hold_walk_spawns_cows_that_attack_after_each_cast() {
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
        let grid = pgm(&env("D2R_HOLD_PGM"));
        let script: serde_json::Value = serde_json::from_slice(&std::fs::read(env("D2R_HOLD_SCRIPT")).unwrap()).unwrap();
        let start: Vec<f32> = env("D2R_HOLD_START").split(',').map(|v| v.trim().parse().unwrap()).collect();
        let casts: Vec<f32> = env("D2R_HOLD_CASTS").split(',').map(|v| v.trim().parse().unwrap()).collect();
        let fps = script["fps"].as_f64().unwrap_or(60.0) as f32;
        // Per frame: player position and walking flag. A walk_to leg is held until reached (viewer INJECT).
        let run_hd_s = 28.125f32;
        let mut track: Vec<([f32; 3], bool)> = Vec::new();
        let mut p = [start[0], 0.0, start[1]];
        for seg in script["segments"].as_array().unwrap() {
            let n = seg["frames"].as_u64().unwrap() as usize;
            let to = seg["walk_to"].as_array().map(|a| [a[0].as_f64().unwrap() as f32, a[1].as_f64().unwrap() as f32]);
            let mut i = 0;
            while i < n || to.is_some_and(|t| (t[0] - p[0]).hypot(t[1] - p[2]) > 0.5) {
                let mut walking = false;
                if let Some(t) = to {
                    let (dx, dz) = (t[0] - p[0], t[1] - p[2]);
                    let d = dx.hypot(dz);
                    if d > 0.5 {
                        let s = (run_hd_s / fps).min(d);
                        let q = [p[0] + dx / d * s, 0.0, p[2] + dz / d * s];
                        let c = d2r_game::path::cell_of([q[0], q[2]]);
                        assert_eq!(grid.mask(c), 0, "walk leg to {t:?} crosses a closed cell at {q:?}");
                        p = q;
                        walking = true;
                    }
                }
                track.push((p, walking));
                i += 1;
                assert!(i < 20 * n.max(60), "walk leg to {to:?} not reached");
            }
        }
        let total = track.len();
        eprintln!("hold walk: {total} frames ({:.1} s) on the {}x{} map", total as f32 / fps, grid.w, grid.h);
        for ring in [60.0f32, 90.0, 120.0] {
            with_units(|r| *r = crate::map_units::UnitRegistry::new());
            // order8: the hold's env rules (D2R_MONSTERS_EVERY_S / _MAX), defaults when unset.
            let mut sim = MonsterSim::new(UnitKind::hell_bovine(), 3101, SpawnRules::from_env());
            sim.freeze_of = |_| Vec::new();
            let mut cur = 0u64;
            let mut attacks: Vec<f32> = Vec::new();
            let mut spawns = 0;
            for (f, (pl, walking)) in track.iter().enumerate() {
                let hidden = move |q: [f32; 3]| (q[0] - pl[0]).hypot(q[2] - pl[2]) > ring;
                let floor = |_: f32, _: f32| Some(0.0f32);
                sim.tick(&grid, &Frame { player: *pl, walking: *walking, dt: 1.0 / fps, floor: &floor, hidden: &hidden });
                // order8: at each cast frame, the nearest live cow (D2R_CAST_AT_UNIT aims at it) and the Ice Blast
                // contact frame estimate: release 20 frames (hth_cast 0.333 s, SOURCE) + distance / 28.125 HD/s
                // (iceblast speed, the viewer's plan line); unit radius and melee offsets ignored (HOST APPROXIMATION).
                if let Some(c) = casts.iter().find(|c| (**c * fps).round() as usize == f) {
                    let mut d: Vec<f32> = crate::map_units::live_units().into_iter().map(|u| (u.pos[0] - pl[0]).hypot(u.pos[2] - pl[2])).collect();
                    d.sort_by(f32::total_cmp);
                    let near = d.first().copied().unwrap_or(f32::INFINITY);
                    // A killed target leaves the next one: cast k meets about the (k+1)-th nearest when every hit kills.
                    let k = casts.iter().position(|x| x == c).unwrap_or(0);
                    let kth = d.get(k).copied().unwrap_or(f32::INFINITY);
                    eprintln!("ring {ring} HD: cast at {c} s (frame {f}): nearest live cow {near:.1} HD (contact estimate frame {:.0}); if every earlier cast killed: {kth:.1} HD (frame {:.0}); live distances {:?}", f as f32 + 20.0 + near / 28.125 * fps, f as f32 + 20.0 + kth / 28.125 * fps, d.iter().map(|v| v.round() as i32).collect::<Vec<_>>());
                }
                for e in with_units(|r| r.events_since(&mut cur)) {
                    match e.kind {
                        UnitEventKind::Spawned => spawns += 1,
                        UnitEventKind::PlayerAttacked { melee: true, .. } => attacks.push(f as f32 / fps),
                        _ => {}
                    }
                }
            }
            let after = |a: f32, b: f32| attacks.iter().filter(|t| **t >= a && **t < b).count();
            let ends: Vec<f32> = casts.iter().skip(1).copied().chain([total as f32 / fps]).collect();
            let per_cast: Vec<usize> = casts.iter().zip(&ends).map(|(a, b)| after(*a + 0.5, *b)).collect();
            eprintln!("ring {ring} HD: spawned {spawns}, melee hits {} (first {:?} s), hits after each cast {per_cast:?}", attacks.len(), attacks.first());
            assert!(spawns > 0, "ring {ring}: no cow spawned");
            assert!(per_cast.iter().all(|n| *n > 0), "ring {ring}: a cast window has no melee hit: {per_cast:?}");
        }
    }
}
