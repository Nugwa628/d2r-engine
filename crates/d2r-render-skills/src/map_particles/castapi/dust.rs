//! The overlay dust program `data/hd/vfx/particles/overlays/common/dust/vfx_dust.particles` (overlay.txt
//! `dust`, the Leap landing puff; `siege_beast_dust`, Siege Beast Stomp) packs its authored screen alignment and
//! lighting.
//!
//! SOURCE (the program, 23 layers): the puff layers 3 / 20 (`DustKickupLarge*`) and 22 (`DustKickupSmall`) are
//! `GeometryBillboard` records with `General.BillboardingMode` 0 (ScreenAligned), a 2x2 atlas and `FastLit`
//! (NormalWrap 1, NormalBend 0.3). The cast pack spec bakes atlas mode-0 quads toward the fixed inspection camera and
//! packs unlit: from the game camera the puffs drew as thin upright streaks and as unlit emissive smoke, which read
//! as a fainter puff than the retail capture. HOST POLICY as footprint (the same record kind): `screen-aligned.d12`
//! for atlas mode-0 quads, the basis built from the current eye at draw time, and the `FastLit` records packed lit
//! (packaging `EffectSpec::lit`; records without those flags are unchanged). No source value changes.
//!
//! `D2R_DUST_SA=0` packs the former baked unlit records (its own cache key).

/// The program file stem.
pub(crate) const DUST_STEM: &str = "vfx_dust";

/// On unless `D2R_DUST_SA=0|off`.
pub(crate) fn on() -> bool {
    !matches!(std::env::var("D2R_DUST_SA").map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("0" | "off"))
}

/// `program` is the overlay dust program (both `atlas_screen_aligned` and
/// `lit`).
pub(crate) fn dust_program(program: &str) -> bool {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    on() && file.strip_suffix(".particles").unwrap_or(&file) == DUST_STEM
}

/// The shards of a burst potion: `FastLit` atlas quads on white base textures, so unlit they drew as white specks.
pub(crate) fn lit_debris_program(program: &str) -> bool {
    program.eq_ignore_ascii_case(crate::prepared::packaging::POTION_SHARDS)
}

/// The cast pack params part (an own cache key per setting).
pub(crate) fn params() -> &'static str {
    if on() { " dust-sa-lit" } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dust_program_matches_stem_only() {
        assert!(dust_program("data/hd/vfx/particles/overlays/common/dust/vfx_dust.particles"));
        assert!(dust_program("DATA/HD/VFX/PARTICLES/OVERLAYS/COMMON/DUST/VFX_DUST.PARTICLES"));
        assert!(!dust_program("data/hd/vfx/particles/overlays/common/dust/vfx_dust_small.particles"));
        let shards = crate::prepared::packaging::POTION_SHARDS;
        assert!(lit_debris_program(shards) && !dust_program(shards));
        assert!(crate::map_particles::hitend::ground_contact_program(shards));
        assert!(!dust_program("data/hd/vfx/particles/footprints/fx_hardpathdirt_footprint.particles"));
    }

    /// The puff records are class-0 atlas quads, the only lit records packaging packs (footprint `lit_supported`).
    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "needs the extracted dust program (D2R_ROOT)"]
    fn dust_lit_records_are_atlas_quads() {
        let root = std::env::var("D2R_ROOT").expect("D2R_ROOT");
        let bytes = std::fs::read(format!("{root}/.local/extracted/data/hd/vfx/particles/overlays/common/dust/vfx_dust.particles")).unwrap();
        let p = d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap();
        assert!(crate::footprint::lit_supported(&p));
    }
}
