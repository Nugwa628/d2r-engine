//! receives_decals (row preset-decals-model-receiver): the in-world Standard props receive the ground decals.
//!
//! SOURCE (`ps_models_p` permutation 0, the pair the props draw with; docs SHADERS.md "t30-t32 are declared as 2D
//! arrays"): the model PS has the same decal loop as the terrain PS. It runs under `cb2[20].x & 16` over the `t4 & 63`
//! decal entries of the pixel's light bin and samples t30 / t31 / t32 (RGB / NRM / MISC arrays) with s1; every read is
//! inside that loop. Act I props carry lightMask 19 = 1 | 2 | 16 (RESEARCH 1.4), so the original draws the decals on
//! them.
//!
//! Before (HOST CHOICE, labelled in `map_standard`): the Standard banks cleared bit 16 and t30..t32 were typed
//! NULLs, so the props never received a decal.
//!
//! Here: the prop shadow receiver (`crate::prop_receiver`) is built from
//! `standard_translate::decal_receiver_program()`, the shadow receiver with t30..t32 physical (translator profile
//! `map-standard-decal-receiver1209-v1`). Its t4 / t5 / t8 are this module's own light grid ([`ModelDecals::grid`]):
//! each frame it takes the shared grid (the point lights, D == 0) and, in a frame with decals, the terrain decal
//! receiver's decal-carrying grid over it (decal records first, then the point lights; the PS point loop starts at
//! D). Its t30..t32 are the terrain receiver's decal arrays (the same textures). The scene sets bit 16 only in the banks
//! of the windows bound with this pipeline, and only in frames whose terrain decal receiver packed decals; every other
//! Standard bank keeps the bit off.
//!
//! Off: `D2R_MODEL_DECALS=0` (the shadow receiver pair, bit 16 cleared as before). Needs the terrain decals
//! (`D2R_DECALS`) and the prop receiver (`D2R_PROP_RECEIVER`, scene shadows on).
use crate::decal_arrays::DecalArrays;
use crate::map_decal_receiver as dr;

/// Default on; `D2R_MODEL_DECALS=0` keeps the props on the shadow receiver pair with bit 16 cleared.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| switch(std::env::var("D2R_MODEL_DECALS").ok().as_deref()) && dr::decals_enabled())
}
/// Diagnostics: `D2R_MODEL_DECALS_TRACE=1` describes each decal receiver window once (draw split, CB2[20].x census).
pub fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MODEL_DECALS_TRACE").is_ok_and(|v| v.trim() == "1"))
}
fn switch(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

/// The decal arrays and the light grid the decal receiver windows bind.
pub struct ModelDecals {
    pub arrays: DecalArrays,
    /// t4 / t5 / t8 of the decal receiver pipeline ([`dr::DECAL_GRID_BYTES`]).
    pub grid: [wgpu::Buffer; 3],
    /// The grid holds a decal-carrying form (or nothing yet): the next shared-grid upload writes every row.
    pub dirty: bool,
}

impl ModelDecals {
    /// None with the switch off.
    pub fn new(device: &wgpu::Device) -> Option<Self> {
        if !on() {
            println!("1209 model decals OFF (D2R_MODEL_DECALS=0 or D2R_DECALS=0): Standard banks keep bit 16 cleared");
            return None;
        }
        let grid = dr::DECAL_GRID_BYTES.map(|size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("1209 model decal receiver light grid"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        Some(Self { arrays: DecalArrays::new(device), grid, dirty: true })
    }

    pub fn views(&self) -> [wgpu::TextureView; 3] {
        self.arrays.views.clone()
    }
}

/// Base light-grid upload decision for `ModelDecals::grid` before `Decals::stage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseUploadPlan {
    SkipForDecals,
    Upload { fresh: bool },
}

/// Skips base upload when decals will overwrite the grid this frame; otherwise consumes `dirty`.
pub fn plan_base_upload(dirty: &mut bool, decals_pending: bool) -> BaseUploadPlan {
    if decals_pending {
        BaseUploadPlan::SkipForDecals
    } else {
        BaseUploadPlan::Upload { fresh: std::mem::take(dirty) }
    }
}

/// Reconciles `dirty` after `Decals::stage`, returning true when a skipped base upload must run as fallback.
pub fn finish_decal_stage(dirty: &mut bool, plan: BaseUploadPlan, decals_staged: bool) -> bool {
    if decals_staged {
        *dirty = true;
        false
    } else if plan == BaseUploadPlan::SkipForDecals {
        *dirty = false;
        true
    } else {
        false
    }
}

/// The decal gate a decal receiver window's draws read (PS CB2[20].x bit 16, written into the per-draw root 16 copy by
/// `StandardWindow::set_decal_bit`): on only for decal receiver windows in frames with packed decals, and
/// `D2R_DECAL_BANK16` applies as on the terrain. GPU A/B 1 found that the frame bank's root 16 ([`bank`]) is not
/// what the Standard PS binds as CB2 (900 unit-light rule: a per-draw copy written at bind).
pub fn bit(decal_window: bool, decals_active: bool) -> bool {
    decal_window && decals_active && dr::bank_bit()
}

/// Frame bank bit 16 of a window (the frame guard's view of the flag word): set only for decal receiver windows in
/// frames with packed decals (`D2R_DECAL_BANK16` applies as on the terrain).
pub fn bank(decal_window: bool, decals_active: bool, bank: &mut [u8]) -> crate::Result<()> {
    if decal_window && decals_active {
        dr::set_decal_flag(bank, dr::bank_bit())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Evidence dump for the deep-decal question: the authored transform and fades of every decal entity in the
    /// prefabs whose decals sit 2..6 units below the floor (`D2R_GAME_FILES`).
    #[test]
    #[ignore = "requires the installed game files"]
    fn deep_decal_prefab_transforms() {
        d2r_assets::gamefiles::require();
        let g = d2r_assets::gamefiles::active().unwrap();
        for rel in ["data/hd/env/model/act1/barracks/act1_barracks_props_prefabs/pf_bones06.json",
            "data/hd/env/model/act1/barracks/act1_barracks_props_prefabs/pf_bones05.json",
            "data/hd/env/preset/act1/court/courtn.json"] {
            let bytes = g.read(rel).unwrap_or_else(|e| panic!("{rel}: {}", e.0));
            let text = String::from_utf8_lossy(&bytes);
            let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
            for e in v["entities"].as_array().into_iter().flatten() {
                let comps = e["components"].as_array().cloned().unwrap_or_default();
                let Some(decal) = comps.iter().find(|c| c["type"] == "DecalDefinitionComponent") else { continue };
                let transform = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent");
                println!("DEEP {rel} {} transform {} decal edgeFade {} heightFade {} diffuse {}", e["name"],
                    transform.map_or("none".into(), |t| serde_json::json!({"position": t["position"], "orientation": t["orientation"], "scale": t["scale"]}).to_string()),
                    decal["edgeFade"], decal["heightFade"], decal["diffuseMap"]);
            }
        }
    }

    /// lightmask item 4 (evidence, no tuning): the channel textures the deep decals bind and their
    /// threshold. The decal loop (decoded `ps_models_p`) with record flag 0x40 samples MISC slot 3 (`ORM$A`) and
    /// multiplies the alpha by `saturate((orm_a - thresholdValue) * slope + 0.5)`, so `orm_a > thresholdValue` is the
    /// half-opacity point; the diffuse alpha (slot 1, `ALB$A`) is the coverage. Prints mip-0 statistics per texture.
    #[test]
    #[ignore = "requires the installed game files"]
    fn deep_decal_textures_and_thresholds() {
        d2r_assets::gamefiles::require();
        let g = d2r_assets::gamefiles::active().unwrap();
        let channel = |path: &str| -> Option<Vec<u8>> {
            let rel = d2r_assets::gamefiles::normal(path)?;
            let bytes = g.read(&rel).ok()?;
            let t = d2r_assets::texture::read_texture(&bytes).ok()?;
            let m = &t.mips[0];
            println!("DEEP texture {path}: tag {} format {:?} {}x{} mips {}", t.source_format, t.format, m.width, m.height, t.mips.len());
            match t.format {
                d2r_assets::texture::Format::Bc4 => d2r_assets::terrain_arrays::decode_bc4(&m.bytes, m.width, m.height).ok(),
                _ => None,
            }
        };
        let stats = |name: &str, v: &[u8], cut: f32| {
            let n = v.len().max(1) as f64;
            let mean = v.iter().map(|&x| x as f64).sum::<f64>() / n / 255.0;
            let above = v.iter().filter(|&&x| x as f32 / 255.0 > cut).count() as f64 / n;
            let nonzero = v.iter().filter(|&&x| x > 0).count() as f64 / n;
            println!("DEEP   {name}: mean {mean:.3} nonzero {nonzero:.3} above {cut} {above:.3}");
        };
        let base = "data/hd/env/texture/global/decal/global/";
        // (decal, thresholdValue, thresholdHardness) as authored in the presets (census of 3991 env JSONs).
        for (decal, value, hardness) in [("blood_splatter02", 0.5f32, 1.0f32), ("blood_splatter03", 0.0, 1.0), ("bloodstain01", 0.0, 1.0)] {
            use d2r_particles::decal_ecs as de;
            let def = de::DecalDefinition::from_json(&serde_json::json!({"thresholdValue": value, "thresholdHardness": hardness}));
            let ident: [[f32; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1.0 } else { 0.0 }));
            let rec = de::pack_ecs(&de::EcsDecal::construct(&def, [0; 8], None), &ident, &ident);
            let flags = u16::from_le_bytes([rec[0x3e], rec[0x3f]]);
            println!("DEEP {decal}: thresholdValue {value} thresholdHardness {hardness} record flag 0x40 {} bytes +34 {} +35 {}",
                flags & 0x40 != 0, rec[0x34], rec[0x35]);
            let alb = channel(&format!("{base}{decal}_ALB$A.texture"));
            let orm = channel(&format!("{base}{decal}_ORM$A.texture"));
            if let Some(a) = &alb { stats("ALB$A", a, 0.5); }
            if let Some(o) = &orm { stats("ORM$A", o, value); }
            if let (Some(a), Some(o)) = (&alb, &orm) && a.len() == o.len() {
                let both = a.iter().zip(o).filter(|(a, o)| **a as f32 / 255.0 > 0.5 && **o as f32 / 255.0 > value).count();
                println!("DEEP   coverage ALB$A > 0.5 and ORM$A > {value}: {:.3}", both as f64 / a.len() as f64);
            }
            if orm.is_none() { println!("DEEP   ORM$A: not installed"); }
        }
    }

    #[test]
    fn switch_and_bank_bit_only_on_decal_windows() {
        assert!(switch(None));
        assert!(switch(Some("1")));
        assert!(!switch(Some("0")));
        assert!(!switch(Some(" 0 ")));
        let at = dr::BANK_FLAG_OFFSET;
        let fresh = || {
            let mut b = vec![0u8; at + 4];
            b[at] = 3; // lightMask 1 | 2 as the setter leaves it
            b
        };
        let flags = |b: &[u8]| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        for (window, active) in [(false, false), (false, true), (true, false)] {
            let mut b = fresh();
            bank(window, active, &mut b).unwrap();
            assert_eq!(flags(&b), 3, "window {window} active {active}");
        }
        let mut b = fresh();
        bank(true, true, &mut b).unwrap();
        assert_eq!(flags(&b), if dr::bank_bit() { 19 } else { 3 });
        // The PS gate (per-draw root 16 copy) follows the same rule.
        for (window, active) in [(false, false), (false, true), (true, false)] {
            assert!(!bit(window, active), "window {window} active {active}");
        }
        assert_eq!(bit(true, true), dr::bank_bit());
    }

    #[test]
    fn base_upload_skips_dead_writes_and_falls_back_when_decals_fail_or_vanish() {
        let mut dirty = true;

        let p0 = plan_base_upload(&mut dirty, true);
        assert_eq!(p0, BaseUploadPlan::SkipForDecals);
        assert!(!finish_decal_stage(&mut dirty, p0, true));
        assert!(dirty);

        for _ in 0..5 {
            let p = plan_base_upload(&mut dirty, true);
            assert_eq!(p, BaseUploadPlan::SkipForDecals);
            assert!(!finish_decal_stage(&mut dirty, p, true));
            assert!(dirty);
        }

        let p_off = plan_base_upload(&mut dirty, false);
        assert_eq!(p_off, BaseUploadPlan::Upload { fresh: true });
        assert!(!dirty);
        assert!(!finish_decal_stage(&mut dirty, p_off, false));
        assert!(!dirty);

        let p_steady_off = plan_base_upload(&mut dirty, false);
        assert_eq!(p_steady_off, BaseUploadPlan::Upload { fresh: false });
        assert!(!finish_decal_stage(&mut dirty, p_steady_off, false));

        let p_fail = plan_base_upload(&mut dirty, true);
        assert_eq!(p_fail, BaseUploadPlan::SkipForDecals);
        assert!(finish_decal_stage(&mut dirty, p_fail, false));
        assert!(!dirty);

        let p_re_on = plan_base_upload(&mut dirty, true);
        assert_eq!(p_re_on, BaseUploadPlan::SkipForDecals);
        assert!(!finish_decal_stage(&mut dirty, p_re_on, true));
        assert!(dirty);
        let p_fail_dirty = plan_base_upload(&mut dirty, true);
        assert_eq!(p_fail_dirty, BaseUploadPlan::SkipForDecals);
        assert!(finish_decal_stage(&mut dirty, p_fail_dirty, false));
        assert!(!dirty);
    }
}
