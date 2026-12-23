//! camp step 2: camp fires (TikiTorch1, RogueBonfire, WaypointOutsideAct1) as original
//! object-attached particle effects, and the town map effects the pieces already place but no
//! recorded bundle covers (FX_ForgeFX, mist01, town fog, ambient haze, pond flies).
//! The Cold Plains cott7 preset also references the three Tristram building effects below.
//!
//! Programs: the installed `.particles`, packed in-process by the prep packaging port into the
//! prepared cache entry [`ENTRY`] (`prepared/camp-fire/bundles/fx-<key>/...`, nothing
//! game-derived ships). Settings (no new parameter):
//! * object fires: the forest altar object-effect capture settings (native root word 0, slot
//!   added, owner rotation = the object's UnitRoot `rotationOverride`, object state per
//!   [`OBJECT_STATE`]; no screen-aligned sidecar). The soft PS follows the definition for every
//!   program: the original SOFT_PARTICLES=1 PS wherever the renderer declares SoftParticles, with
//!   the definition's soft distance (soft/soft), written as `source-soft11.d12` on every soft
//!   non-ribbon record, meshes too (soft_birth: the original binder reads
//!   `SoftParticles.SoftnessDistance` for every SoftParticles renderer). The altar spec's "no soft PS"
//!   was a copied capture setting, not a source value (removed 2026-11-19);
//! * town map effects: the fog20/mist30/FogBase map-effect settings (reference seed, slot added,
//!   soft PS, screen-aligned atlas quads).
//! A program packaging refuses is reported (`906 camp effect <file> WITHHELD (<reason>)`).
//!
//! Placements: the plan's DS1 object layer (coldplains `MapPlan::preset_units`, plan-local HD
//! = viewer world x/z): objects.txt record -> `data/hd/objects/objects.json` key (record order) ->
//! `data/hd/objects/<asset_path>/<key>.json`, one placement per entity with a
//! `VfxDefinitionComponent`. HYPOTHESES (console + wiki, not tuned):
//! * world y = 0 (ground height of the object unit UNRESOLVED; as `object_effects`);
//! * the VFX entity's authored position is rotated by the root `rotationOverride` and added to the
//!   unit position (root rotation of objects UNRESOLVED: `doNotInheritRotation=false` selects the
//!   unit heading branch per wiki "Unit root rotation and missile heading");
//! * object state per program [`OBJECT_STATE`] (torch 0, waypoint fire 2 Opened from the D2MOO town waypoint init;
//!   bonfire placements from the ClientFn 14 rule at the clock start and switched live, campfire) and the
//!   VFX-only fires start in Opened using the legacy InitFn 22 evidence (later state changes UNRESOLVED).
//! Object models are not placed (`906 object <name> WITHHELD (model placement)`).
use d2r_assets::prepared::{self, Inputs, Outputs, Preparer};
use d2r_map::map_vfx::{VfxPlacement, WindowKey};
use d2r_map::placement::PresetUnit;
use crate::map_particles::{Catalogue, ParticleEffect, ObjectEffect, ParticleOwner};
use crate::map_pieces::WindowEffects;
use crate::prepared::packaging;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Prepared cache entry of the camp programs.
pub const ENTRY: &str = "camp-fire";
/// (installed program, bundle key, object effect).
pub const PROGRAMS: [(&str, &str, bool); 70] = [
    ("data/hd/vfx/particles/objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles", "1137torch", true),
    ("data/hd/vfx/particles/objects/env_wood/rogue_bonfire/rogue_bonfire.particles", "1137bonfire", true),
    ("data/hd/vfx/particles/objects/waypoint_portals/waypoint_fire/vfx_waypoint_fire.particles", "1137wpfire", true),
    ("data/hd/vfx/particles/env/act1/outdoors/fx_forgefx.particles", "1137forge", false),
    ("data/hd/vfx/particles/env/act1/town/fx_act1town_mist01.particles", "1137mist01", false),
    ("data/hd/vfx/particles/env/act1/town/fx_act1town_fog_20x20.particles", "1137townfog", false),
    ("data/hd/vfx/particles/env/common/generic/fx_ambienthaze_low_10x10.particles", "1137haze", false),
    ("data/hd/vfx/particles/env/act1/outdoors/fx_act1outdoors_pondflies_10x20.particles", "1137pondflies", false),
    // Map effects the Act I pieces place but no qualified recording covers
    // (witness w3 `unresolved_effects`: fogground 7 (bord6, cairn2), pondflies_small 3, tavern lantern 1 (cott5)).
    // Same town map-effect settings; `D2R_PLACED=0` leaves them out ([`PLACED`]).
    ("data/hd/vfx/particles/env/act1/outdoors/fx_fogground.particles", "1137fogground", false),
    ("data/hd/vfx/particles/env/act1/outdoors/fx_pondflies_small.particles", "1137pondsmall", false),
    ("data/hd/vfx/particles/env/act2/town/fx_light_tavern_latern.particles", "1137tavernlantern", false),
    ("data/hd/vfx/particles/objects/vfx_only/fire_small/vfx_fire_small.particles", "1137firesmall", true),
    ("data/hd/vfx/particles/objects/vfx_only/fire_medium/vfx_fire_medium.particles", "1137firemedium", true),
    ("data/hd/vfx/particles/objects/vfx_only/fire_large/vfx_fire_large.particles", "1137firelarge", true),
    ("data/hd/vfx/particles/env/act1/tristram/fx_act1tristram_beam_horizontal.particles", "1137beamhorizontal", false),
    ("data/hd/vfx/particles/env/act1/tristram/fx_act1tristram_beam_vertical.particles", "1137beamvertical", false),
    ("data/hd/vfx/particles/env/act1/tristram/fx_act1tristram_firewall_10x10.particles", "1137tristramfirewall", false),
    // Act II town braziers (`Brazier2`, `DesertBrazierShort`,
    // `DesertBrazierTall`, `FloorBrazier`).
    ("data/hd/vfx/particles/objects/braziers/brazier_2/vfx_brazier2_neutral.particles", "1137brazier2", true),
    ("data/hd/vfx/particles/objects/braziers/desert_brazier_short/vfx_desertbarziershort_neutral.particles", "1137desertbraziershort", true),
    ("data/hd/vfx/particles/objects/braziers/desert_brazier_tall/vfx_desertbarziertall_neutral.particles", "1137desertbarziertall", true),
    ("data/hd/vfx/particles/objects/braziers/floor_brazier/vfx_floorbrazier_opened.particles", "1137floorbrazier", true),
    // Harrogath town torches, BBQ fire & chandeliers.
    ("data/hd/vfx/particles/objects/braziers/e_town_torch/vfx_etowntorch_neutral.particles", "1137etowntorch", true),
    ("data/hd/vfx/particles/objects/braziers/tiki_torch_2/vfx_tikitorch2_neutral.particles", "1137tikitorch2", true),
    ("data/hd/vfx/particles/objects/characters/b_b_q/vfx_bbq.particles", "1137bbq", true),
    ("data/hd/vfx/particles/objects/env_manmade/chan/vfx_chan.particles", "1137chan", true),
    // 2026-12-07, Batch 11 Acts I-V dungeon/world braziers & torches:
    // Act I
    ("data/hd/vfx/particles/objects/braziers/brazier/vfx_brazier_opened.particles", "1137brazier", true),
    ("data/hd/vfx/particles/objects/braziers/brazier_3/vfx_brazier3_operating.particles", "1137brazier3", true),
    ("data/hd/vfx/particles/objects/braziers/rogue_torch_1/vfx_roguetorch1_neutral.particles", "1137roguetorch1", true),
    ("data/hd/vfx/particles/objects/braziers/rogue_torch_2/vfx_roguetorch2_neutral.particles", "1137roguetorch2", true),
    ("data/hd/vfx/particles/objects/braziers/town_torch/vfx_towntorch_neutral.particles", "1137towntorch", true),
    ("data/hd/vfx/particles/objects/braziers/wall_torch_1/vfx_walltorch1_opened.particles", "1137walltorch1", true),
    // Act II
    ("data/hd/vfx/particles/objects/braziers/torch_act_2/vfx_torchact2_neutral_1.particles", "1137torchact2", true),
    ("data/hd/vfx/particles/objects/braziers/tomb_wall_torch_left/vfx_tombwalltorchleft_neutral.particles", "1137tombwalltorchleft", true),
    ("data/hd/vfx/particles/objects/braziers/tomb_wall_torch_right/vfx_tombwalltorchright_neutral.particles", "1137tombwalltorchright", true),
    // Act III
    ("data/hd/vfx/particles/objects/braziers/jungle_brazier/vfx_junglebrazier_opened.particles", "1137junglebrazier", true),
    ("data/hd/vfx/particles/objects/braziers/jungle_torch_2/vfx_jungletorch_neutral.particles", "1137jungletorch2", true),
    ("data/hd/vfx/particles/objects/braziers/kurast_torch/vfx_kurasttorch_neutral.particles", "1137kurasttorch", true),
    ("data/hd/vfx/particles/objects/braziers/sewer_torch/vfx_sewertorch_neutral.particles", "1137sewertorch", true),
    ("data/hd/vfx/particles/objects/braziers/torch_1_temple/vfx_torch1temple_neutral.particles", "1137torch1temple", true),
    ("data/hd/vfx/particles/objects/braziers/torch_2_temple/vfx_torch2temple_neutral.particles", "1137torch2temple", true),
    // Act IV
    ("data/hd/vfx/particles/objects/braziers/hell_brazier_4/vfx_hellbrazier4_neutral.particles", "1137hellbrazier4", true),
    // Act V
    ("data/hd/vfx/particles/objects/braziers/baal_torch/vfx_baaltorch_neutral.particles", "1137baaltorch", true),
    ("data/hd/vfx/particles/objects/braziers/baal_torch_1/vfx_baaltorch1_neutral.particles", "1137baaltorch1", true),
    ("data/hd/vfx/particles/objects/braziers/baal_torch_2/vfx_baaltorch2_neutral.particles", "1137baaltorch2", true),
    ("data/hd/vfx/particles/objects/braziers/torch_baal_1/vfx_torchbaal1_neutral.particles", "1137torchbaal1", true),
    ("data/hd/vfx/particles/objects/braziers/torch_baal_2/vfx_torchbaal2_neutral.particles", "1137torchbaal2", true),
    ("data/hd/vfx/particles/objects/braziers/e_torch_1/vfx_etorch1_neutral.particles", "1137etorch1", true),
    ("data/hd/vfx/particles/objects/braziers/e_torch_b/vfx_etorchb_neutral.particles", "1137etorchb", true),
    ("data/hd/vfx/particles/objects/braziers/ice_cave_torch_1/vfx_icecavetorch1_neutral.particles", "1137icecavetorch1", true),
    ("data/hd/vfx/particles/objects/braziers/ice_cave_torch_2/vfx_icecavetorch2_neutral.particles", "1137icecavetorch2", true),
    ("data/hd/vfx/particles/objects/braziers/summit_torch/vfx_summittorch_neutral.particles", "1137summittorch", true),
    // Throne of Destruction Baal braziers, Act IV Hellfires, Flame1 & Tristram fires.
    ("data/hd/vfx/particles/objects/braziers/baal_brazier/vfx_baal_brazier_opened.particles", "1137baalbrazier", true),
    ("data/hd/vfx/particles/objects/vfx_only/flame_1/vfx_flame_1.particles", "1137flame1", true),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_1/vfx_hellfire_1.particles", "1137hellfire1", true),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_2/vfx_hellfire_2.particles", "1137hellfire2", true),
    ("data/hd/vfx/particles/objects/vfx_only/hellfire_3/vfx_hellfire_3.particles", "1137hellfire3", true),
    ("data/hd/vfx/particles/env/act1/tristram/fx_act1tristram_fire_tiny.particles", "1137tristfiretiny", false),
    ("data/hd/vfx/particles/env/act1/tristram/fx_act1tristram_smolder.particles", "1137tristsmolder", false),
    // Act V siege burning pits/bodies/logs/hellgate, Countess crypt fire pentagram & dungeon/temple candles.
    // Batch 18 unlocked `vfx_e_burning_pit` and `vfx_e_burning_bodies1` via cyclic `Light.Color` (Semantic 100) bind in `d2r-particles`
    // and `fx_act3temple_candle_flame_20precent` via probabilistic pack-seed retry (0..16).
    ("data/hd/vfx/particles/objects/env_organic/burning_pit/burning_pit.particles", "1137burningpit", true),
    ("data/hd/vfx/particles/objects/characters/e_burning_pit/vfx_e_burning_pit.particles", "1137eburningpit", true),
    ("data/hd/vfx/particles/objects/characters/e_burning_bodies_1/vfx_e_burning_bodies1.particles", "1137eburningbodies1", true),
    ("data/hd/vfx/particles/objects/env_wood/burning_logs/burning_logs.particles", "1137burninglogs", true),
    ("data/hd/vfx/particles/objects/env_organic/eh_gate/vfx_eh_gate.particles", "1137ehgate", true),
    ("data/hd/vfx/particles/env/act1/crypts/fx_act1crypt_fire_pentagram.particles", "1137cryptpentagram", false),
    ("data/hd/vfx/particles/env/common/generic/vfx_candle_flame.particles", "1137candleflame", false),
    ("data/hd/vfx/particles/env/common/generic/vfx_candle_light.particles", "1137candlelight", false),
    ("data/hd/vfx/particles/env/common/generic/vfx_candle_light_lrg.particles", "1137candlelightlrg", false),
    ("data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_flame.particles", "1137templecandleflame", false),
    ("data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_flame_20precent.particles", "1137templecandle20", false),
    ("data/hd/vfx/particles/env/act3/temple/fx_act3temple_candle_light.particles", "1137templecandlelight", false),
];
/// placed keys (ON by default; `D2R_PLACED=0` turns them off at catalogue load).
pub const PLACED: [&str; 6] = [
    "1137fogground", "1137pondsmall", "1137tavernlantern",
    "1137beamhorizontal", "1137beamvertical", "1137tristramfirewall",
];
fn placed_on() -> bool {
    std::env::var("D2R_PLACED").map_or(true, |v| v != "0")
}
/// Programs with BillboardingMode 4 (capsule) quad layers (torch 19, waypoint 20/23, bonfire 28,
/// and VFX-only small/medium/large fires 11/13/11). Withheld per
/// layer from 2026-11-19 (the Diablo Flame Circle rule); capsule (root GO 2026-11-20 11:55) packs them with
/// the original 6-vertex capsule expansion (packaging `axial_quads`, `map_particles::capsule`). ON by
/// default; `D2R_CAPSULE=0` skips their draws at run time (the entry stays the same).
const CAPSULE_PROGRAMS: [&str; 6] = [
    "1137torch", "1137bonfire", "1137wpfire",
    "1137firesmall", "1137firemedium", "1137firelarge",
];
/// `__a_ObjectState` per object program (evidence printed per placement):
/// objects.txt modes NU 0 / OP 1 / ON 2, Lit0 = 0 for all three classes (mode 0 has no light, so a
/// burning fire is not mode 0). grass object_fires: the bonfire flame layers 24/26/30-33 are
/// spawned only by `__e_Operating` (state 1); the waypoint fire main flame layer 18 only at state 2;
/// the torch is identical at states 0-3. The game's InitFn mapping (0 / 8 / 17) is UNRESOLVED.
/// Bounded source check (root, 2026-11-19): D2MOO 2eef3a65 `OBJECTS_InitFunction17_Waypoint`
/// (source/D2Game/src/OBJECTS/ObjRgn.cpp:158) sets OBJMODE_OPENED for a waypoint in a town room;
/// installed objmode.txt row 2 = Opened (ON). InitFn 0 (RogueBonfire) has no init function, its spawn
/// mode is the preset's and stays UNRESOLVED. (TikiTorch1 InitFn 8 `OBJECTS_InitFunction08_Torch`,
/// Objects.cpp:840, also sets OPENED; its program is identical at states 0-3, kept at 0.)
/// campfire: the bonfire entry is the prepared capture state only; placements take the ClientFn 14 mode
/// (`crate::world_host::campfire`) and follow its live re-check.
/// The VFX-only fires have InitFn 22, Mode0 = 0, Mode2 = 1. D2MOO's fire init sends a
/// neutral spawn to Opened (2). Using that as the HD state is a hypothesis.
const FIRE_OPENED_EVIDENCE: &str =
    "HYPOTHESIS: objects.txt InitFn 22, Mode0=0, Mode2=1; D2MOO OBJECTS_InitFunction22_Fire opens a neutral spawn";
const OBJECT_STATE: [(&str, i32, &str); 19] = [
    ("1137torch", 0, ""),
    ("1137bonfire", 1, "HYPOTHESIS: game InitFn mapping UNRESOLVED; state 0 has no light in objects.txt Lit0 and no flame routes"),
    ("1137wpfire", 2, "SOURCE: D2MOO ObjRgn.cpp:158 OBJECTS_InitFunction17_Waypoint sets OBJMODE_OPENED in a town room; objmode.txt Opened = 2"),
    ("1137firesmall", 2, FIRE_OPENED_EVIDENCE),
    ("1137firemedium", 2, FIRE_OPENED_EVIDENCE),
    ("1137firelarge", 2, FIRE_OPENED_EVIDENCE),
    ("1137brazier2", 0, ""),
    ("1137desertbraziershort", 0, ""),
    ("1137desertbarziertall", 0, ""),
    ("1137floorbrazier", 2, FIRE_OPENED_EVIDENCE),
    ("1137etowntorch", 0, ""),
    ("1137tikitorch2", 0, ""),
    ("1137bbq", 0, ""),
    ("1137chan", 0, ""),
    ("1137brazier", 2, FIRE_OPENED_EVIDENCE),
    ("1137brazier3", 1, FIRE_OPENED_EVIDENCE),
    ("1137walltorch1", 2, FIRE_OPENED_EVIDENCE),
    ("1137junglebrazier", 2, FIRE_OPENED_EVIDENCE),
    ("1137baalbrazier", 2, FIRE_OPENED_EVIDENCE),
];
fn object_state(key: &str) -> i32 {
    OBJECT_STATE.iter().find(|(k, _, _)| *k == key).map_or(0, |(_, s, _)| *s)
}
fn object_state_evidence(key: &str) -> &'static str {
    OBJECT_STATE.iter().find(|(k, _, _)| *k == key).map_or("", |(_, _, e)| *e)
}
/// Bundle key of an installed program path (case-insensitive, as the HD definitions spell it).
fn program_key(filename: &str) -> Option<&'static str> {
    let name = |p: &str| p.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
    PROGRAMS.iter().find(|(src, _, _)| name(src) == name(filename)).map(|(_, k, _)| *k)
}
/// Whether `filename` is packed and placed by `camp_fx` (so `object_fx` skips duplicates on
/// preset-bound objects while still spawning non-camp programs such as Cairn Stone blue glow VFX).
pub fn has_program(filename: &str) -> bool {
    program_key(filename).is_some()
}
/// Owner rotation of the capture (every camp object root declares this `rotationOverride`).
const OWNER_Q: [f32; 4] = [0.0, 0.3826834, 0.0, 0.9238795];
/// Placement id flag of camp object effects (`object_effects` uses bit 63 alone).
const CAMP_ID: u64 = 0xC000_0000_0000_0000;

/// `lit` = camplit: the original FastLit/FullLit variant per renderer (packaging applies it only to
/// renderers whose definition sets FastLit or FullLit; the rest of a program stays unlit).
fn specs(lit: bool) -> Vec<packaging::EffectSpec> {
    use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
    PROGRAMS
        .iter()
        .map(|(source, key, object)| packaging::EffectSpec {
            key: key.to_string(),
            source: source.to_string(),
            frames: 600,
            sim: InstanceConfig {
                seed: if *object { SeedPolicy::Native { root_word: 0 } } else { SeedPolicy::Reference },
                slot_rule: SlotRule::ReferenceAddsSlot,
                owner_q: object.then_some(OWNER_Q),
                object_state: object.then_some(object_state(key)),
                native_axes: std::env::var_os("D2R_MAP_NATIVE_AXES").map_or(true, |v| v != "0"),
                ..Default::default()
            },
            soft_ps: true,
            atlas_screen_aligned: !object,
            lit,
            withhold_capsule_quads: false,
        })
        .collect()
}

/// The soft distance sidecar on every soft record (the soft PS samples t38 on meshes too).
/// Meshes whose vertex type declares `DiffuseColor0` keep their original vertex paint
/// (`vertex-colors.d12`) and the VERTEX_ALPHA=1 VS (the waypoint's fx_mesh_fireballVertPaint: 98 of 291
/// vertices alpha < 0.2; without it the mesh draws at uniform alpha with a hard silhouette).
/// v7: quads in billboarding mode 2/3 (forge layer 9 mode 3, pond flies layer 3 mode 2) pack with the
/// original billboarder equations (`axial_quads`).
/// v8: the placed programs ([`PLACED`]) join the entry (same options).
/// v9 (camplit, lit entry only: kind [`ENTRY_LIT`]; the unlit entry keeps v8 and its bytes): every
/// FastLit/FullLit renderer packs the original POPCORN_LIGHTING VS/PS with its `source-lit.d12` (NormalWrap
/// factor, NormalBend flag/factor from the definition). A program with a lit BillboardingMode 1 renderer
/// ([`lit_mode1`]), or one packaging refuses lit, packs unlit under `fx-<key>-unlit` and the report says why.
/// v9 unlit / v10 lit (capsule): the BillboardingMode 4 capsule layers of [`CAPSULE_PROGRAMS`] pack as
/// records (6-vertex capsule template, per-frame Axis0, `billboard-mode.d12` = 4) instead of being withheld;
/// the report lists them under `capsule_layers1137`.
/// Plain FastLit `Diablo_Uber`
/// billboards (modes 0 / 2 / 5, no FullLit, no atlas) pack with the original lit popcorn shaders and their source
/// normals (`PackOptions::cinematic_fastlit_billboards`, the rule qualified for the cinematic ambient and front-end
/// floor haze programs). Before, packaging refused them lit and the camp packed the whole program UNLIT: the Act I
/// camp mist `fx_act1town_mist01` (mode 5, FastLit) drew unlit as a dense white plume. No source value changes.
/// `D2R_CAMP_FASTLIT=0` = former packing.
pub fn camp_fastlit() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_CAMP_FASTLIT").map_or(true, |v| v.trim() != "0");
        println!("regress camp FastLit billboards: {}", if on { "original lit path (D2R_CAMP_FASTLIT=0 = former unlit fallback)" } else { "OFF: former unlit fallback" });
        on
    })
}

fn pack_options() -> packaging::PackOptions {
    packaging::PackOptions { soft_all_records: true, painted_meshes: true, axial_quads: true, cinematic_fastlit_billboards: camp_fastlit(), ..Default::default() }
}

/// Prepared cache entry of the lit camp programs.
pub const ENTRY_LIT: &str = "camp-fire-lit";
/// The prepared entry: every program packed (a refused one is listed in `camp-report.json`).
/// V10 unlit / v11 lit add the VFX-only fires and the cott7 building effects.
pub struct CampFire(pub bool);
impl Preparer for CampFire {
    fn kind(&self) -> String {
        if self.0 { ENTRY_LIT.into() } else { ENTRY.into() }
    }
    fn version(&self) -> u32 {
        // 19 / 18: drharro Batch 18 cyclic Light.Color bind (`vfx_e_burning_pit`, `vfx_e_burning_bodies1`) + probabilistic seed retry (`fx_act3temple_candle_flame_20precent`) -> 70/70 camp PVM.
        // 18 / 17: drharro Batch 14 Act V siege burning pits/bodies/logs/eh_gate, Countess fire pentagram & dungeon/temple candles (12 programs).
        // 17 / 16: drharro Batch 13 Baal braziers, Flame1, Hellfires 1..3, and Tristram burning fire/smolder (7 programs).
        // 16 / 15: drharro Batch 11 Acts I-V dungeon/world braziers & torches (26 programs).
        // 15 / 14: drharro Batch 9 Act V Harrogath town torches, BBQ fire & chandeliers
        // (`1137etowntorch`, `1137tikitorch2`, `1137bbq`, `1137chan`).
        // 14 / 13: drharro Act II Lut Gholein brazier fires (`1137brazier2`, `1137desertbraziershort`,
        // `1137desertbarziertall`, `1137floorbrazier`) + multi-state capacity (0/1/2) on `1137wpfire` so
        // waypoint Operating (`__e_Operating`) taller initial flame burst renders.
        // 13 / 12: drharro native_axes=true (selector 0, Y-up) for camp & cott7 building fire effects.
        // 12 / 11: shape_frame Shape samples in the graph's Y-up frame (bonfire, waypoint fire, tiki torch, pond flies)
        if self.0 { 19 } else { 18 }
    }
    fn label(&self) -> String {
        if self.0 { "camp fires and town effects (lit)".into() } else { "camp fires and town effects".into() }
    }
    fn params(&self) -> Vec<u8> {
        format!("{}{}{}", d2r_particles::pvm::bind::shape_frame_tag(), crate::prepared::packaging::pack_rev_tag(), if camp_fastlit() { "fastlit" } else { "" }).into_bytes() // shape_frame: own key under D2R_SHAPE_FRAME=0; paladin packrev HOOK: native vector field / soft ribbon pair (empty when both are off)
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        let s = packaging::Session::new(input, "camp")?;
        let mut report = Vec::new();
        for spec in specs(self.0) {
            let capsule = |spec: &packaging::EffectSpec| if CAPSULE_PROGRAMS.contains(&spec.key.as_str()) { capsule_layers(&s, &spec.source) } else { Ok(Vec::new()) };
            let mut opts = pack_options();
            if spec.key == "1137wpfire" {
                opts.capacity_hosts = crate::world_host::object_fx::waypoint_state_hosts(&spec.sim, 2);
            }
            // A lit BillboardingMode 1 renderer (bent normals not ported) packs the program unlit.
            let mode1 = if spec.lit {
                match lit_mode1(&s, &spec.source) {
                    Ok(m) => Ok(m),
                    Err(e) => Err(e),
                }
            } else {
                Ok(Vec::new())
            };
            let mut pack_try = |sp: &packaging::EffectSpec| -> d2r_assets::Result<usize> {
                let r = packaging::pack_with(&s, sp, &opts, out);
                // Probabilistic emitters (e.g. `fx_act3temple_candle_flame_20precent.particles`)
                // may roll the unlit branch under the single default pack seed. Retry deterministic native seeds 0..16
                // for non-light-only programs so the bundle packs renderable geometry while runtime keeps per-placement seeds.
                if let Err(ref e) = r
                    && e.0.contains("no renderable mesh/billboard samples")
                    && !super::is_light_only_file(&sp.source)
                {
                    for seed in 0u32..16 {
                        let mut alt = sp.clone();
                        alt.sim.seed = d2r_particles::pvm::SeedPolicy::Native { root_word: seed };
                        if let Ok(n) = packaging::pack_with(&s, &alt, &opts, out) {
                            return Ok(n);
                        }
                    }
                }
                r
            };
            let first = match mode1 {
                Ok(m) if m.is_empty() => pack_try(&spec),
                Ok(m) => Err(d2r_assets::Error(format!("lit BillboardingMode 1 renderer {}: bent normals not ported, UNRESOLVED", m.join(", ")))),
                Err(e) => Err(e),
            };
            // A refused program leaves its partial folder unused: the report decides what loads.
            match first {
                Ok(n) => report.push(json!({"key": spec.key, "source": spec.source, "records": n, "capsule_layers1137": capsule(&spec)?})),
                Err(e) if spec.lit => {
                    // Unlit fallback in its own folder (the lit attempt may have written part of fx-<key>).
                    let unlit = packaging::EffectSpec { key: format!("{}-unlit", spec.key), lit: false, ..spec.clone() };
                    match pack_try(&unlit) {
                        Ok(n) => report.push(json!({"key": spec.key, "bundle": format!("fx-{}", unlit.key), "source": spec.source, "records": n, "capsule_layers1137": capsule(&spec)?, "lit_refused": e.0})),
                        Err(e2) => report.push(json!({"key": spec.key, "source": spec.source, "refused": e2.0, "lit_refused": e.0})),
                    }
                }
                Err(e) => report.push(json!({"key": spec.key, "source": spec.source, "refused": e.0})),
            }
        }
        s.write_textures(out)?;
        out.put("camp-report.json", serde_json::to_vec_pretty(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

/// `layer/renderer` of every BillboardingMode 4 renderer (capsule: packed as capsules).
fn capsule_layers(s: &packaging::Session, source: &str) -> d2r_assets::Result<Vec<String>> {
    let bytes = s.game(source).map_err(|e| d2r_assets::Error(e.to_string()))?;
    let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| d2r_assets::Error(format!("{source}: {e:?}")))?;
    let mut out = Vec::new();
    for (li, lp) in program.layers.iter().enumerate() {
        for ri in 0..lp.renderers.len() {
            let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64).map_err(|e| d2r_assets::Error(e.to_string()))?;
            if props.get("General.BillboardingMode") == Some(&4) {
                out.push(format!("{li}/{ri}"));
            }
        }
    }
    Ok(out)
}

/// `layer/renderer` of every FastLit/FullLit renderer in BillboardingMode 1 (camplit: packaging refuses such
/// a quad lit; the decoded camp programs have none, so this is a guard, not a tuning).
fn lit_mode1(s: &packaging::Session, source: &str) -> d2r_assets::Result<Vec<String>> {
    let bytes = s.game(source).map_err(|e| d2r_assets::Error(e.to_string()))?;
    let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| d2r_assets::Error(format!("{source}: {e:?}")))?;
    let mut out = Vec::new();
    for (li, lp) in program.layers.iter().enumerate() {
        for ri in 0..lp.renderers.len() {
            let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64).map_err(|e| d2r_assets::Error(e.to_string()))?;
            let lit = props.get("FastLit").copied().unwrap_or(0) != 0 || props.get("FullLit").copied().unwrap_or(0) != 0;
            if lit && props.get("General.BillboardingMode") == Some(&1) {
                out.push(format!("{li}/{ri}"));
            }
        }
    }
    Ok(out)
}

/// `<program> <layer/renderer>` of every capsule layer whose draws are off (`D2R_CAPSULE=0`; receipt).
static CAPSULE_LINES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn withheld_capsule_layers() -> Vec<String> {
    CAPSULE_LINES.lock().map(|v| v.clone()).unwrap_or_default()
}

fn file_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Bind `camp-fire[-lit]` directly in memory via `direct` (zero disk files).
/// Off: `D2R_CAMP_DIRECT_PVM=0` (or `D2R_CAST_DIRECT_PVM=0`).
pub const DIRECT_PVM_ENV: &str = "D2R_CAMP_DIRECT_PVM";
pub fn direct_pvm_on() -> bool {
    crate::prepared::packaging::direct::direct_pvm_on()
        && std::env::var(DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Bind all camp fire / town map particle programs directly from CASC in parallel (zero disk files).
fn extend_catalogue_direct(cat: &mut Catalogue, repo: &Path, lit: bool) -> Vec<String> {
    use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect_in};
    use d2r_particles::pvm::EffectInstance;
    let t0 = std::time::Instant::now();
    let entry_name = if lit { ENTRY_LIT } else { ENTRY };
    println!(
        "906 camp effects {} (direct {entry_name}; D2R_CAMP_LIT=0 or --particle-lighting 0 = unlit; {DIRECT_PVM_ENV}=0: prepared disk cache)",
        if lit { "LIT per FastLit/FullLit renderer" } else { "unlit" }
    );
    let legacy = repo.join(".local/extracted");
    let session = match DirectSession::shared(&legacy) {
        Ok(s) => s,
        Err(e) => {
            println!("906 camp effects WITHHELD (direct session: {})", e.0);
            return vec![];
        }
    };
    let all_specs = specs(lit);
    let total = all_specs.len();
    let opts = pack_options();
    struct CampDirectOut {
        key: String,
        source: String,
        skipped_placed: bool,
        effect: Option<std::sync::Arc<ParticleEffect>>,
        lit_refused: Option<String>,
        refused: Option<String>,
        capsules: Vec<String>,
    }
    let slots: Vec<std::sync::Mutex<Option<CampDirectOut>>> = (0..total).map(|_| std::sync::Mutex::new(None)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(total).max(1);
    let placed_on = placed_on();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                if d2r_assets::stop::requested() {
                    break;
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(spec) = all_specs.get(i) else { break };
                if PLACED.contains(&spec.key.as_str()) && !placed_on {
                    *slots[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(CampDirectOut {
                        key: spec.key.clone(),
                        source: spec.source.clone(),
                        skipped_placed: true,
                        effect: None,
                        lit_refused: None,
                        refused: None,
                        capsules: Vec::new(),
                    });
                    continue;
                }
                let mode1 = if spec.lit { session.lit_mode1_layers(&spec.source).unwrap_or_default() } else { Vec::new() };
                let first = if mode1.is_empty() {
                    bind_direct_effect_in(&session, spec, &opts, None, "camp")
                } else {
                    Err(d2r_assets::Error(format!("lit BillboardingMode 1 renderer {}: bent normals not ported, UNRESOLVED", mode1.join(", "))))
                };
                let (effect, lit_refused, refused) = match first {
                    Ok(e) => (Some(e), None, None),
                    Err(e) if spec.lit => {
                        let unlit = packaging::EffectSpec { key: format!("{}-unlit", spec.key), lit: false, ..spec.clone() };
                        match bind_direct_effect_in(&session, &unlit, &opts, None, "camp") {
                            Ok(e2) => (Some(e2), Some(e.0), None),
                            Err(e2) => (None, Some(e.0), Some(e2.0)),
                        }
                    }
                    Err(e) => (None, None, Some(e.0)),
                };
                // Zero-tick EffectInstance check to enforce exact host-function parity.
                let (effect, refused) = match effect {
                    Some(e) => {
                        let check = e
                            .direct_pvm
                            .as_ref()
                            .map(|d| EffectInstance::new(d.program.clone(), spec.sim.clone()).map(|_| ()));
                        match check {
                            Some(Err(err)) => (None, Some(err.0)),
                            _ => (Some(e), refused),
                        }
                    }
                    None => (None, refused),
                };
                let capsules = if effect.is_some() && CAPSULE_PROGRAMS.contains(&spec.key.as_str()) {
                    session.capsule_layers(&spec.source).unwrap_or_default()
                } else {
                    Vec::new()
                };
                *slots[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(CampDirectOut {
                    key: spec.key.clone(),
                    source: spec.source.clone(),
                    skipped_placed: false,
                    effect,
                    lit_refused,
                    refused,
                    capsules,
                });
            });
        }
    });
    let mut loaded = Vec::new();
    let mut templates = 0usize;
    for slot in slots {
        let Some(out) = slot.into_inner().unwrap_or_else(|p| p.into_inner()) else { continue };
        let _ = out.key;
        if out.skipped_placed {
            println!("906 camp effect {} off (D2R_PLACED=0)", file_name(&out.source));
            continue;
        }
        if let Some(why) = out.refused {
            if super::is_light_only_file(&out.source) && super::light_only_on() {
                println!("906 camp effect {} light-only: no particle bundle (direct: {why}); its Light layers are admitted per placement by lantern (D2R_CAMP_LIGHTONLY=0 off)", file_name(&out.source));
            } else {
                println!("906 camp effect {} WITHHELD (direct: {why})", file_name(&out.source));
            }
            continue;
        }
        if let Some(why) = out.lit_refused {
            println!("906 camp effect {} packed UNLIT ({why})", file_name(&out.source));
        }
        if let Some(e) = out.effect {
            let lit_n = e.records.iter().filter(|r| r.files.contains_key("source-lit.d12")).count();
            templates += e.records.len();
            println!("906 camp effect {} loaded ({} template records, {lit_n} lit, direct {entry_name})", file_name(&out.source), e.records.len());
            for l in out.capsules {
                if crate::map_particles::capsule_on() {
                    println!("906 camp effect {} layer {l} drawn (capsule: original BillboardingMode 4 capsule expansion from the current eye; default UVs, UV flag producer UNRESOLVED; D2R_CAPSULE=0 off)", file_name(&out.source));
                } else {
                    println!("906 camp effect {} layer {l} OFF (D2R_CAPSULE=0; its draws count as zero-area skips; rest of the program drawn)", file_name(&out.source));
                    if let Ok(mut v) = CAPSULE_LINES.lock() {
                        v.push(format!("{} {l}", file_name(&out.source)));
                    }
                }
            }
            cat.effects.entry(out.source.clone()).or_insert(e);
            loaded.push(out.source);
        }
    }
    println!(
        "906 camp effects direct: {} of {total} programs bound ({templates} template records, 0 disk files) in {:.0} ms ({DIRECT_PVM_ENV}=0: prepared {entry_name})",
        loaded.len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    loaded
}

/// Adds the packed camp programs to the start catalogue (before it is shared). Returns the
/// loaded keys; every failure is printed and withholds only that program.
/// `lit` = `--particle-lighting` on and not `D2R_CAMP_LIT=0`: the lit entry [`ENTRY_LIT`].
pub fn extend_catalogue(cat: &mut Catalogue, repo: &Path, lit: bool) -> Vec<String> {
    if direct_pvm_on() {
        return extend_catalogue_direct(cat, repo, lit);
    }
    let prep = CampFire(lit);
    let entry_name = prep.kind();
    println!("906 camp effects {} (prepared {entry_name}; D2R_CAMP_LIT=0 or --particle-lighting 0 = unlit)", if lit { "LIT per FastLit/FullLit renderer" } else { "unlit" });
    let entry = (|| -> Result<prepared::Entry, String> {
        let cache = prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
        let source = prepared::source_or(vec![repo.join(".local/extracted")]);
        cache.ensure(&prep, source.as_ref()).map_err(|e| e.0)
    })();
    let entry = match entry {
        Ok(e) => e,
        Err(e) => {
            println!("906 camp effects WITHHELD (prepared entry {entry_name}: {e})");
            return vec![];
        }
    };
    let report: Vec<Value> = match std::fs::read(entry.dir.join("camp-report.json")).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => {
            println!("906 camp effects WITHHELD (prepared entry {entry_name} report: {e})");
            return vec![];
        }
    };
    let mut loaded = Vec::new();
    for r in &report {
        let (key, source) = (r["key"].as_str().unwrap_or(""), r["source"].as_str().unwrap_or(""));
        if PLACED.contains(&key) && !placed_on() {
            println!("906 camp effect {} off (D2R_PLACED=0)", file_name(source));
            continue;
        }
        if let Some(why) = r["refused"].as_str() {
            // A light-only
            // program (GeometryLight renderers only) has no particle bundle by design; lantern simulates it per
            // placement and admits its light. Only D2R_CAMP_LIGHTONLY=0 leaves it out.
            if super::is_light_only_file(source) && super::light_only_on() {
                println!("906 camp effect {} light-only: no particle bundle (pack: {why}); its Light layers are admitted per placement by lantern (D2R_CAMP_LIGHTONLY=0 off)", file_name(source));
            } else {
                println!("906 camp effect {} WITHHELD (pack: {why})", file_name(source));
            }
            continue;
        }
        if let Some(why) = r["lit_refused"].as_str() {
            println!("906 camp effect {} packed UNLIT ({why})", file_name(source));
        }
        let bundle = entry.dir.join("bundles").join(r["bundle"].as_str().map_or(format!("fx-{key}"), str::to_string));
        match ParticleEffect::load(source, &bundle, &entry.dir) {
            Ok(e) if !refused_records(&e, &bundle).is_empty() => {
                // The renderer refuses (fatal for the whole viewer) a quad record whose recorded enabled
                // frame has a zero source axis ("degenerate source axis; no replacement"); the program is
                // withheld whole: the native sources are indexed by record, so a record cannot be dropped.
                println!("906 camp effect {} WITHHELD (records {} refused by the renderer: enabled frames with a degenerate source axis, plane-oriented quad orientation UNRESOLVED)", file_name(source), refused_records(&e, &bundle).join(", "));
            }
            Ok(e) => {
                let lit_n = e.records.iter().filter(|r| r.files.contains_key("source-lit.d12")).count();
                println!("906 camp effect {} loaded ({} records, {lit_n} lit, prepared {entry_name})", file_name(source), e.records.len());
                for l in r["capsule_layers1137"].as_array().into_iter().flatten() {
                    if crate::map_particles::capsule_on() {
                        println!("906 camp effect {} layer {} drawn (capsule: original BillboardingMode 4 capsule expansion from the current eye; default UVs, UV flag producer UNRESOLVED; D2R_CAPSULE=0 off)", file_name(source), l.as_str().unwrap_or("?"));
                    } else {
                        println!("906 camp effect {} layer {} OFF (D2R_CAPSULE=0; its draws count as zero-area skips; rest of the program drawn)", file_name(source), l.as_str().unwrap_or("?"));
                        if let Ok(mut v) = CAPSULE_LINES.lock() {
                            v.push(format!("{} {}", file_name(source), l.as_str().unwrap_or("?")));
                        }
                    }
                }
                cat.effects.entry(source.to_string()).or_insert(e);
                loaded.push(source.to_string());
            }
            Err(e) => println!("906 camp effect {} WITHHELD (bundle load: {e})", file_name(source)),
        }
    }
    loaded
}

/// `layer/renderer (frames enabled/refused)` of every record whose enabled recorded frames fail the
/// renderer's own export_particles (identity camera: the refusals are camera-independent axis checks), other
/// than `Error::ZeroAreaQuad` (skipped and counted by the renderer since arrow 4ff8fa20).
pub fn refused_records(e: &ParticleEffect, bundle: &Path) -> Vec<String> {
    let id: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 10., 1.];
    // The bundle may be an in-entry pack; loose files read as before.
    let eff: Value = crate::map_particles::pack::read_file(&bundle.join("effect.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let mut out = Vec::new();
    for (ri, r) in e.records.iter().enumerate() {
        let (mut on, mut bad) = (0, 0);
        for f in (0..r.store.frames()).filter(|f| r.enabled(*f)) {
            on += 1;
            // arrow 4ff8fa20: a zero-area plane quad is skipped and counted by the renderer, not fatal.
            bad += matches!(crate::map_particles::export_particles(r, f, &id, &id, &id), Err(e) if !matches!(e, crate::Error::ZeroAreaQuad(_))) as usize;
        }
        if bad > 0 {
            let rec = &eff["records"][ri];
            out.push(format!("{}/{} ({bad} of {on} enabled frames)", rec["layer"], rec["renderer"]));
        }
    }
    out
}

/// `objects.json` keys in file order (the objects.txt record order; serde_json maps are sorted).
fn object_keys(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if !t.starts_with('"') || !t.contains("asset_path") {
            continue;
        }
        let key = t[1..].split('"').next().unwrap_or("").to_string();
        let asset = t.split("\"asset_path\"").nth(1).and_then(|r| r.split('"').nth(1)).unwrap_or("").to_string();
        out.push((key, asset));
    }
    out
}

fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let (u, w) = ([q[0], q[1], q[2]], q[3]);
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|x| 2.0 * x);
    let c = cross(u, t);
    [v[0] + w * t[0] + c[0], v[1] + w * t[1] + c[1], v[2] + w * t[2] + c[2]]
}

/// One HD object definition: root rotation, VFX entities (name, filename, local position, hard kill),
/// whether it declares a model.
#[derive(Clone, Debug, Default)]
struct HdObject {
    q: [f64; 4],
    do_not_inherit_rotation: Option<bool>,
    state_machine: Option<String>,
    hide_all_mesh_when_opened: bool,
    vfx: Vec<(String, String, [f64; 3], bool)>,
    model: bool,
    root_pos: [f64; 3],
    root_scale: [f64; 3],
    /// Model parts: (filename, local position, local orientation x y z w, local scale x y z, the entity has a
    /// `PhysicsClothDefinitionComponent`, authored `ModelDefinitionComponent.visibleLayers`).
    models: Vec<(String, [f64; 3], [f64; 4], [f64; 3], bool, Option<u32>)>,
}
fn hd_object(def: &Value) -> HdObject {
    let mut o = HdObject { q: [0., 0., 0., 1.], root_scale: [1., 1., 1.], ..Default::default() };
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let tr = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent");
        let pos = tr.map(|c| [0, 1, 2].map(|i| c["position"][["x", "y", "z"][i]].as_f64().unwrap_or(0.))).unwrap_or([0.; 3]);
        let orient = tr.filter(|c| c["orientation"].is_object()).map(|c| [0, 1, 2, 3].map(|i| c["orientation"][["x", "y", "z", "w"][i]].as_f64().unwrap_or(if i == 3 { 1. } else { 0. }))).unwrap_or([0., 0., 0., 1.]);
        let scale = tr.filter(|c| c["scale"].is_object()).map(|c| [0, 1, 2].map(|i| c["scale"][["x", "y", "z"][i]].as_f64().unwrap_or(1.))).unwrap_or([1., 1., 1.]);
        let cloth = comps.iter().any(|c| c["type"] == "PhysicsClothDefinitionComponent");
        for c in comps.iter().filter(|c| c["type"] == "ModelDefinitionComponent") {
            if let Some(f) = c["filename"].as_str() {
                let vis = c["visibleLayers"].as_u64().and_then(|m| u32::try_from(m).ok());
                o.models.push((f.to_string(), pos, orient, scale, cloth, vis));
            }
        }
        for c in &comps {
            match c["type"].as_str() {
                Some("UnitRootComponent") => {
                    if c["rotationOverride"].is_object() {
                        let r = &c["rotationOverride"];
                        o.q = [r["x"].as_f64().unwrap_or(0.), r["y"].as_f64().unwrap_or(0.), r["z"].as_f64().unwrap_or(0.), r["w"].as_f64().unwrap_or(1.)];
                    }
                    o.root_pos = pos;
                    o.root_scale = scale;
                    o.do_not_inherit_rotation = c["doNotInheritRotation"].as_bool();
                    o.state_machine = c["state_machine_filename"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                    o.hide_all_mesh_when_opened = c["hideAllMeshWhenInOpenedMode"].as_bool().unwrap_or(false);
                }
                Some("VfxDefinitionComponent") => {
                    if let Some(f) = c["filename"].as_str() {
                        o.vfx.push((e["name"].as_str().unwrap_or("").to_string(), f.to_string(), pos, c["hardKillOnDestroy"].as_bool().unwrap_or(false)));
                    }
                }
                Some("ModelDefinitionComponent") => o.model = true,
                _ => {}
            }
        }
    }
    o
}

/// Snapshot of `unit_ray::on()` and the loaded `FloorMap` field set for re-lifting preset
/// models and effects when late collision floors (such as the Harrogath waypoint platform) load.
type FloorSnap = (bool, Vec<(String, std::sync::Arc<crate::map_viewer::HeightField>)>);

fn floor_snap_matches(snap: &Option<FloorSnap>, floor: &crate::map_viewer::FloorMap) -> bool {
    let hosted = crate::unit_ray::on();
    snap.as_ref().is_some_and(|(h, fields)| {
        *h == hosted
            && fields.len() == floor.fields.len()
            && fields
                .iter()
                .zip(&floor.fields)
                .all(|((ka, a), (kb, b))| ka == kb && std::sync::Arc::ptr_eq(a, b))
    })
}

fn capture_floor_snap(floor: &crate::map_viewer::FloorMap) -> FloorSnap {
    (
        crate::unit_ray::on(),
        floor.fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    )
}

/// Camp object effects by window (built once from the plan's preset units).
#[derive(Default)]
pub struct CampFx {
    objects: BTreeMap<WindowKey, Vec<ObjectEffect>>,
    pub lines: Vec<String>,
    /// Per placement id, the preset unit's plan HD point and its rotated entity
    /// offset; [`Self::floor`] stands the placement on the unit's floor.
    grounds: BTreeMap<u64, ([f32; 2], [f64; 3])>,
    /// The floor-placed world position of each placement whose unit floor was found.
    lifted: BTreeMap<u64, [f64; 3]>,
    /// Frames since the last floor query of the placements still without a floor.
    wait: u32,
    /// Last `FloorMap` snapshot applied by [`Self::floor_map`].
    floor_snap: Option<FloorSnap>,
}

/// Camp object effects and models stand on the floor under their preset unit (the server object path's
/// rule, `object_fx`: unit-ray floor height at the unit point, drawn at its foot). `D2R_CAMP_FLOOR=0`: y 0 as
/// before (HYPOTHESIS y 0 of camp).
pub fn camp_floor_on() -> bool {
    std::env::var("D2R_CAMP_FLOOR").map_or(true, |v| v != "0")
}
/// Live server quest objects whose state-driven VFX (`__a_ObjectState`) are owned by `object_fx`
/// rather than statically baked at Neutral mode by `camp_fx`.
fn is_live_quest_object(rec: i32) -> bool {
    matches!(rec, 342 | 376 | 392..=396 | 546 | 558 | 563 | 565 | 566)
}

/// Frames between floor queries for the camp placements whose floor is not loaded yet.
const FLOOR_RETRY: u32 = 15;
impl CampFx {
    /// `env`: campfire modes of the EnvEffect objects at appearance (program, mode, evidence line).
    pub fn from_plan(repo: &Path, units: &[PresetUnit], env: &[(&str, u32, String)]) -> Self {
        let mut me = Self::default();
        let env_of = |key: &str| env.iter().find(|(program, _, _)| program_key(program) == Some(key));
        let state = |key: &str| env_of(key).map_or_else(|| object_state(key), |e| e.1 as i32);
        let evidence = |key: &str| env_of(key).map_or_else(|| object_state_evidence(key).to_string(), |e| format!("campfire {}", e.2));
        let read = |rel: &str| d2r_assets::gamefiles::read_under(&repo.join(".local/extracted"), rel).map_err(|e| format!("{rel}: {e}"));
        let keys = match read("data/hd/objects/objects.json") {
            Ok(b) => object_keys(&String::from_utf8_lossy(&b)),
            Err(e) => {
                me.say(format!("906 camp objects WITHHELD (objects.json: {e})"));
                return me;
            }
        };
        let mut defs: BTreeMap<String, Result<HdObject, String>> = BTreeMap::new();
        // Prefetch unique HD object JSON definitions in parallel before the deterministic
        // unit pass (`D2R_PIECE_SCENE_PAR=0`: sequential on demand).
        if crate::map_pieces::piece_scene_par_on() {
            let mut unique_paths: Vec<String> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for u in units.iter().filter(|u| u.unit_type == 2) {
                if let Some(rec) = u.objects_record
                    && let Some((key, asset)) = keys.get(rec as usize)
                {
                    let def_path = format!("data/hd/objects/{asset}/{key}.json");
                    if seen.insert(def_path.clone()) {
                        unique_paths.push(def_path);
                    }
                }
            }
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(unique_paths.len());
            if threads >= 2 {
                let next = std::sync::atomic::AtomicUsize::new(0);
                let extracted = repo.join(".local/extracted");
                let loaded: Vec<(String, Result<HdObject, String>)> = std::thread::scope(|s| {
                    let jobs: Vec<_> = (0..threads).map(|_| {
                        s.spawn(|| {
                            let mut out = Vec::new();
                            loop {
                                let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                let Some(path) = unique_paths.get(idx) else { break };
                                let r = d2r_assets::gamefiles::read_under(&extracted, path)
                                    .map_err(|e| format!("{path}: {e}"))
                                    .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()))
                                    .map(|v| hd_object(&v));
                                out.push((path.clone(), r));
                            }
                            out
                        })
                    }).collect();
                    jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
                });
                for (path, res) in loaded {
                    defs.insert(path, res);
                }
            }
        }
        let mut models: BTreeMap<String, usize> = BTreeMap::new();
        let mut placed = 0usize;
        let monsters = units.iter().filter(|u| u.unit_type == 1).count();
        for (i, u) in units.iter().enumerate().filter(|(_, u)| u.unit_type == 2) {
            let class = u.class.clone().unwrap_or_default();
            let Some(rec) = u.objects_record else {
                me.say(format!("906 camp object presetUnits[{i}] id {} WITHHELD (no objects.txt record)", u.id));
                continue;
            };
            // Live server quest objects whose state-driven VFX (`__a_ObjectState`) are owned by `object_fx`:
            // Mephisto HellGate (342), Hellforge (376), Chaos Sanctuary 5 Seals (392..=396),
            // Arreat Summit Ancients Altar (546), Frozen Anya (558), Worldstone / Destruction's End Portals (563, 565, 566).
            if is_live_quest_object(rec) {
                continue;
            }
            let Some((key, asset)) = keys.get(rec as usize) else {
                me.say(format!("906 camp object {class} WITHHELD (objects.json has no key for record {rec})"));
                continue;
            };
            let def_path = format!("data/hd/objects/{asset}/{key}.json");
            let hd = defs
                .entry(def_path.clone())
                .or_insert_with(|| read(&def_path).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())).map(|v| hd_object(&v)))
                .clone();
            let hd = match hd {
                Ok(h) => h,
                Err(e) => {
                    me.say(format!("906 camp object {class} WITHHELD (HD definition {e})"));
                    continue;
                }
            };
            if hd.model && asset != "dummy" {
                *models.entry(class.clone()).or_default() += 1;
            }
            let applied_q = crate::object_pick::applied_root_rotation_rule(&def_path, hd.do_not_inherit_rotation, hd.q.map(|v| v as f32));
            let applied_q64 = applied_q.map(f64::from);
            for (n, (entity, filename, local, hard_kill)) in hd.vfx.iter().enumerate() {
                let off = rotate(applied_q64, *local);
                let (x, y, z) = (u.hd[0] as f64 + off[0], off[1], u.hd[1] as f64 + off[2]);
                let window: WindowKey = (((x / 160.).floor() * 16.) as i32, ((z / 160.).floor() * 16.) as i32);
                let world = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [x, y, z, 1.]];
                let q = applied_q;
                me.grounds.insert(CAMP_ID | (i as u64) << 8 | n as u64, ([u.hd[0] as f32, u.hd[1] as f32], off));
                me.objects.entry(window).or_default().push(ObjectEffect {
                    placement: VfxPlacement {
                        window,
                        entity: format!("camp {class}@presetUnits[{i}]/{entity}"),
                        id: CAMP_ID | (i as u64) << 8 | n as u64,
                        source: format!("plan presetUnits[{i}] objects.txt record {rec} {class} ({def_path})"),
                        filename: filename.clone(),
                        hard_kill_on_destroy: *hard_kill,
                        world,
                    },
                    owner: ParticleOwner { q, state: state(program_key(filename).unwrap_or("")) as u32 },
                });
                placed += 1;
                me.say(format!("906 camp effect {} on {class} presetUnits[{i}] at ({x:.2}, {y:.2}, {z:.2}) window {}-{} (HYPOTHESIS: y 0, offset rotated by rotationOverride, object state {})", file_name(filename), window.0, window.1, state(program_key(filename).unwrap_or(""))));
            }
            // One line per object whose program runs a state other than 0
            // (campfire: and for the EnvEffect objects in either mode).
            if let Some(key) = hd.vfx.iter().filter_map(|v| program_key(&v.1)).find(|k| state(k) != 0 || env_of(k).is_some()) {
                me.say(format!("906 camp object {class} state {} ({})", state(key), evidence(key)));
            }
        }
        let _ = models; // model placement: `load_models`
        if monsters > 0 {
            me.say(format!("906 camp units x{monsters} WITHHELD (monster presets: NPC actors not in scope)"));
        }
        me.say(format!("906 camp objects: {placed} effect placements from {} preset objects", units.iter().filter(|u| u.unit_type == 2).count()));
        me
    }
    fn say(&mut self, line: String) {
        println!("{line}");
        self.lines.push(line);
    }
    /// Adds the camp object effects of each newly applied window.
    pub fn extend(&self, added: &mut [WindowEffects]) {
        for e in added {
            if let Some(v) = self.objects.get(&e.window) {
                e.objects.extend(v.iter().cloned());
            }
        }
    }
    pub fn placements(&self) -> usize {
        self.objects.values().map(Vec::len).sum()
    }
    /// Lift camp effect placements onto their unit floor, re-lifting whenever `floor` gains or
    /// replaces collision/terrain heightfields (e.g. the Harrogath waypoint platform collision
    /// floor admitted after the first drawn frame).
    pub fn floor_map(
        &mut self,
        s: &mut crate::map_particles::ParticleStreamer,
        floor: &crate::map_viewer::FloorMap,
    ) -> Option<String> {
        if !camp_floor_on() {
            return None;
        }
        let fields_changed = !floor_snap_matches(&self.floor_snap, floor);
        if !fields_changed && self.lifted.len() == self.grounds.len() {
            return None;
        }
        if fields_changed {
            self.wait = 0;
            self.floor_snap = Some(capture_floor_snap(floor));
        }
        self.floor_inner(s, &|x, z| floor.unit_height(x, z), fields_changed)
    }

    /// move frame HOOK ( Act IV town waypoint without flames: its fires stood at y 0, 33 units under the
    /// fortress floor): each placement whose unit floor is now loaded moves to the unit's drawn foot plus its entity
    /// offset, in the stored windows (applied later) and in the streamer (resident windows respawn once). One line
    /// when placements moved.
    pub fn floor(&mut self, s: &mut crate::map_particles::ParticleStreamer, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Option<String> {
        if !camp_floor_on() || self.lifted.len() == self.grounds.len() {
            return None;
        }
        self.floor_inner(s, ground, false)
    }

    fn floor_inner(
        &mut self,
        s: &mut crate::map_particles::ParticleStreamer,
        ground: &dyn Fn(f32, f32) -> Option<f32>,
        relift: bool,
    ) -> Option<String> {
        self.wait = self.wait.saturating_sub(1);
        if self.wait > 0 {
            return None;
        }
        self.wait = FLOOR_RETRY;
        let mut new = Vec::new();
        let mut moved_map = BTreeMap::new();
        for (&id, &(hd, off)) in &self.grounds {
            if !relift && self.lifted.contains_key(&id) {
                continue;
            }
            let Some(y) = ground(hd[0], hd[1]) else { continue };
            let [fx, fy, fz] = crate::unit_ray::feet(hd, y);
            let target = [f64::from(fx) + off[0], f64::from(fy) + off[1], f64::from(fz) + off[2]];
            if self.lifted.get(&id).is_some_and(|prev| (0..3).all(|k| (prev[k] - target[k]).abs() <= 1e-4)) {
                continue;
            }
            self.lifted.insert(id, target);
            moved_map.insert(id, target);
            new.push(id);
        }
        if new.is_empty() {
            return None;
        }
        for o in self.objects.values_mut().flatten() {
            if let Some(t) = moved_map.get(&o.placement.id) {
                o.placement.world[3] = [t[0], t[1], t[2], 1.];
            }
        }
        let windows = s.move_placements(&moved_map);
        // The waypoint fires first ( Act II town waypoint without flames).
        let mut lifted: Vec<&ObjectEffect> = self.objects.values().flatten().filter(|o| new.contains(&o.placement.id)).collect();
        lifted.sort_by_key(|o| !o.placement.entity.contains("Waypoint"));
        let names: Vec<String> = lifted.iter().map(|o| format!("{} y {:.2}", o.placement.entity, o.placement.world[3][1])).take(8).collect();
        Some(format!("906 camp floor: {} camp effect placements on their unit floor ({} of {} placed; {windows} resident windows respawned; D2R_CAMP_FLOOR=0: y 0): {}", new.len(), self.lifted.len(), self.grounds.len(), names.join(", ")))
    }
    /// campfire: the placements of `program` in windows applied later take mode `state` (the streamer's
    /// `set_object_state` switches the resident ones).
    pub fn set_object_state(&mut self, program: &str, state: u32) {
        let key = program_key(program);
        for o in self.objects.values_mut().flatten().filter(|o| key.is_some() && program_key(&o.placement.filename) == key) {
            o.owner.state = state;
        }
    }
}

/// View-frustum cull camp props and animated `door` objects (e.g. off-screen
/// `bar_patron_turner`) against `view * projection` using a conservative world AABB (`±36 XZ`, `-16..+48 Y`)
/// before skeletal pose/skinning and model staging. Off: `D2R_DOOR_FRUSTUM_FAST=0`.
pub const DOOR_FRUSTUM_FAST_ENV: &str = "D2R_DOOR_FRUSTUM_FAST";

pub fn door_frustum_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(DOOR_FRUSTUM_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

const STATIC_LAYER_SPEC: (crate::object_pick::ObjectModeLayers, bool) = (crate::object_pick::ObjectModeLayers::constant(u32::MAX), false);

/// Whether the live mode of a server key can change an instance's layer mask: only through hide-when-opened or
/// mode-varying layers. Otherwise the mask is the neutral one in every mode.
pub(crate) fn layer_mask_needs_key(layers: &crate::object_pick::ObjectModeLayers, hide_open: bool) -> bool {
    hide_open || layers.is_mode_varying()
}

/// Whether a camp instance's bound server key can change what is staged for it: its pose (animated part) or its
/// layer mask. The hover highlight needs no per-instance key ([`mark_hovered`]), so every other instance skips the lookup.
pub(crate) fn instance_needs_bound_key(animated: bool, layers: &crate::object_pick::ObjectModeLayers, hide_open: bool) -> bool {
    animated || layer_mask_needs_key(layers, hide_open)
}

/// ORs the hover highlight into `flags` (one per staged instance, in `owners` order) for owners bound to the hovered key.
fn mark_hovered(flags: &mut Vec<bool>, owners: impl ExactSizeIterator<Item = usize>, hovered: &[usize]) {
    if hovered.is_empty() {
        return;
    }
    flags.resize(owners.len(), false);
    for (f, o) in flags.iter_mut().zip(owners) {
        *f |= hovered.contains(&o);
    }
}

pub(crate) fn camp_prop_in_clip(world: &[f32; 16], clip: &[f32; 16]) -> bool {
    let (wx, wy, wz) = (world[12], world[13], world[14]);
    crate::map_shadows::box_in_clip(
        &[[wx - 36.0, wy - 16.0, wz - 36.0], [wx + 36.0, wy + 48.0, wz + 36.0]],
        clip,
    )
}

/// Static object models of the plan's DS1 objects (diablo `ModelInstances`, installed
/// models through the GameFiles-aware source), one world per placed part.
pub struct CampModels {
    pub models: crate::map_actor::ModelInstances,
    pub worlds: Vec<(usize, [f32; 16])>,
    /// The plan preset unit index of each `worlds` entry (same order), for the server objects that
    /// stand on a placed preset (`object_pick::preset_bounds`).
    pub owners: Vec<usize>,
    pub(crate) object_roots: BTreeMap<usize, [f32; 16]>,
    /// The placed preset objects (`object_pick::preset_objects`); a server object bound to
    /// one is drawn here only, and the server object set does not draw it.
    pub presets: Vec<crate::object_pick::PresetObject>,
    pub(crate) hidden_doors: crate::object_pick::actors::hidden_doors::Stage,
    /// ring: the models' own bank ring (created at the first stage).
    ring: Option<crate::map_terrain::BankRing>,
    /// ring: the ring-full line was printed this episode.
    ring_full_said: bool,
    /// The placed (model index, part world) of each `worlds` entry (the door clip
    /// multiplies the world or picks a pose variant each frame), the mode clips and loaded model path of each entry
    /// (`None`: static) and the clip state.
    base: Vec<(usize, [f32; 16])>,
    animated_parts: Vec<Option<(std::sync::Arc<d2r_map::generation::object_anim::ObjectAnim>, String)>>,
    /// Per-entry `(ObjectModeLayers, hide_all_mesh_when_opened)` in `worlds` order.
    layer_specs: Vec<(crate::object_pick::ObjectModeLayers, bool)>,
    doors: crate::object_pick::actors::door_anim::Doors,
    /// The plan HD point of each `worlds` entry's preset unit, the applied floor lift offset
    /// (`None` until placed on a floor), applied root offset per owner, and retry counter.
    grounds: Vec<[f32; 2]>,
    lifted: Vec<Option<[f32; 3]>>,
    owner_lifted: BTreeMap<usize, [f32; 3]>,
    floor_snap: Option<FloorSnap>,
    wait: u32,
    /// Reusable scratch buffers for per-frame culled world staging.
    fw_scratch: Vec<(usize, [f32; 16])>,
    vis_idx_scratch: Vec<usize>,
    bound_keys_scratch: Vec<Option<u64>>,
    shared_frame: crate::shared_bank::Frame,
    sb_scratch: Vec<u8>,
    /// The exact `worlds` subset and its owners that the last culled stage call took
    /// (loadperf XZ / frustum cull), for the bound objects' screen boxes ([`Self::bounds_input`]).
    staged_worlds: Vec<(usize, [f32; 16])>,
    staged_owners: Vec<usize>,
    staged_subset: bool,
    /// Authored `PointLightDefinitionComponent`s extracted from placed object JSONs
    /// (e.g. `malus.json`, `e_flag.json`), handed to `Camp::set_object_lights`.
    pub object_lights: Vec<super::CampLight>,
}
/// `D2R_CAMP_STAGED_BOUNDS=0` gives the bound objects' boxes from the full
/// `worlds` list again (the ZIP 47 behaviour: a culled stage left the Bank without a box).
pub fn staged_bounds_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_CAMP_STAGED_BOUNDS").map_or(true, |v| v.trim() != "0"))
}

#[allow(clippy::too_many_arguments)]
fn apply_model_floor_lift(
    worlds: &mut [(usize, [f32; 16])],
    base: &mut [(usize, [f32; 16])],
    owners: &[usize],
    object_roots: &mut BTreeMap<usize, [f32; 16]>,
    grounds: &[[f32; 2]],
    lifted: &mut [Option<[f32; 3]>],
    owner_lifted: &mut BTreeMap<usize, [f32; 3]>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    relift: bool,
) -> (usize, f32) {
    let mut moved = 0usize;
    let mut roots = std::collections::BTreeSet::new();
    let mut high = 0f32;
    for j in 0..worlds.len().min(grounds.len()) {
        if !relift && lifted[j].is_some() {
            continue;
        }
        let hd = grounds[j];
        let Some(y) = ground(hd[0], hd[1]) else { continue };
        let f = crate::unit_ray::feet(hd, y);
        let d = [f[0] - hd[0], f[1], f[2] - hd[1]];
        let prev = lifted[j].unwrap_or([0.; 3]);
        let step = [d[0] - prev[0], d[1] - prev[1], d[2] - prev[2]];
        if lifted[j].is_some() && step.iter().all(|v| v.abs() <= 1e-4) {
            continue;
        }
        for k in 0..3 {
            worlds[j].1[12 + k] += step[k];
            if let Some(b) = base.get_mut(j) {
                b.1[12 + k] += step[k];
            }
        }
        if let Some(&o) = owners.get(j) {
            if roots.insert(o) {
                let prev_owner = owner_lifted.get(&o).copied().unwrap_or([0.; 3]);
                let owner_step = [d[0] - prev_owner[0], d[1] - prev_owner[1], d[2] - prev_owner[2]];
                if let Some(r) = object_roots.get_mut(&o) {
                    for k in 0..3 {
                        r[12 + k] += owner_step[k];
                    }
                }
                owner_lifted.insert(o, d);
            }
        }
        lifted[j] = Some(d);
        moved += 1;
        high = high.max(y.abs());
    }
    (moved, high)
}

impl CampModels {
    /// (`models`, `worlds`, `owners`) exactly as the last stage call took them, for
    /// `object_pick::preset_bounds`. A culled stage gives its subset; otherwise the full lists.
    pub fn bounds_input(&self) -> (&crate::map_actor::ModelInstances, &[(usize, [f32; 16])], &[usize]) {
        if self.staged_subset && staged_bounds_on() && self.staged_worlds.len() == self.staged_owners.len() {
            (&self.models, &self.staged_worlds, &self.staged_owners)
        } else {
            (&self.models, &self.worlds, &self.owners)
        }
    }

    /// Lift preset models and `object_roots` onto their unit floor, re-lifting whenever `floor`
    /// gains or replaces collision/terrain heightfields (e.g. `physics:harrogath-waypoint` on
    /// `waypoint01_01` after the first drawn frame) so preset-bound waypoints on elevated surfaces
    /// stay aligned with the collision floor.
    pub fn floor_map(&mut self, floor: &crate::map_viewer::FloorMap) -> Option<String> {
        if !camp_floor_on() {
            return None;
        }
        let fields_changed = !floor_snap_matches(&self.floor_snap, floor);
        if !fields_changed && self.lifted.iter().all(Option::is_some) {
            return None;
        }
        if fields_changed {
            self.wait = 0;
            self.floor_snap = Some(capture_floor_snap(floor));
        }
        self.floor_inner(&|x, z| floor.unit_height(x, z), fields_changed)
    }

    /// Each placed
    /// part whose preset unit floor is now loaded moves by the unit's drawn foot (`unit_ray::feet`), the server
    /// object path's rule. One line when parts moved. `D2R_CAMP_FLOOR=0`: y 0 as before.
    pub fn floor(&mut self, ground: &dyn Fn(f32, f32) -> Option<f32>) -> Option<String> {
        if !camp_floor_on() || self.lifted.iter().all(Option::is_some) {
            return None;
        }
        self.floor_inner(ground, false)
    }

    fn floor_inner(&mut self, ground: &dyn Fn(f32, f32) -> Option<f32>, relift: bool) -> Option<String> {
        self.wait = self.wait.saturating_sub(1);
        if self.wait > 0 {
            return None;
        }
        self.wait = FLOOR_RETRY;
        let (moved, high) = apply_model_floor_lift(
            &mut self.worlds,
            &mut self.base,
            &self.owners,
            &mut self.object_roots,
            &self.grounds,
            &mut self.lifted,
            &mut self.owner_lifted,
            ground,
            relift,
        );
        (moved > 0).then(|| format!("906 camp floor: {moved} object model parts on their unit floor ({} of {} placed, largest floor height {high:.2}; D2R_CAMP_FLOOR=0: y 0)", self.lifted.iter().filter(|l| l.is_some()).count(), self.lifted.len()))
    }
    /// ring: stage the camp object instances into the models' own bank ring (one bank window per
    /// instance, 3 frames in flight, sized to the instance count), so they never fill the shared model ring
    /// (root 2026-11-20 05:12, sorcfire finding: 32 camp instances in the 32-window ring_m hid later
    /// stagers). `D2R_CAMP_OWNRING=0`: the shared ring passed by the host, as before. An instance the
    /// ring cannot hold is skipped and counted (`skipped_ring_full`); one console line per episode.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &crate::map_standard::StandardPipeline,
        shared: &mut crate::map_terrain::BankRing,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &crate::map_actor::TerrainWindows,
        frame: u64,
    ) -> crate::Result<()> {
        self.stage_culled(device, queue, pipeline, shared, bank, windows, terrain, frame, None)
    }

    /// [`Self::stage`] with optional drawn-window XZ envelope culling (`[min_x, min_z, max_x, max_z]`,
    /// padded by 32 world units; `D2R_CAMP_CULL_DRAWN=0`: stage every placed instance in the act).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &crate::map_standard::StandardPipeline,
        shared: &mut crate::map_terrain::BankRing,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &crate::map_actor::TerrainWindows,
        frame: u64,
        cull_xz: Option<[f32; 4]>,
    ) -> crate::Result<()> {
        self.stage_culled_clip(device, queue, pipeline, shared, bank, windows, terrain, frame, cull_xz, None)
    }

    /// [`Self::stage_culled`] with optional view-frustum clip matrix (`view * projection`)
    /// so off-screen camp props and animated `door` objects skip pose/skinning and staging
    /// (`D2R_DOOR_FRUSTUM_FAST=0`: fall back to drawn-window XZ envelope only).
    #[allow(clippy::too_many_arguments)]
    pub fn stage_culled_clip(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &crate::map_standard::StandardPipeline,
        shared: &mut crate::map_terrain::BankRing,
        bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>>,
        windows: &std::collections::BTreeMap<String, crate::map_standard::StandardWindow>,
        terrain: &crate::map_actor::TerrainWindows,
        frame: u64,
        cull_xz: Option<[f32; 4]>,
        clip: Option<&[f32; 16]>,
    ) -> crate::Result<()> {
        let before = self.models.skipped_ring_full;
        static CULL_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let cull = cull_xz.filter(|_| *CULL_ON.get_or_init(|| std::env::var("D2R_CAMP_CULL_DRAWN").map_or(true, |v| v.trim() != "0")));
        let frustum_clip = clip.filter(|_| door_frustum_fast_on());
        let fast_door = crate::object_pick::actors::door_anim::door_anim_fast_on();
        let highlight = crate::object_pick::actors::door_anim::highlight_on();
        let hide_open_on = crate::object_pick::hide_opened_door_on();
        let hovered_presets = if highlight { crate::object_pick::actors::door_anim::hovered_presets() } else { Vec::new() };
        let mut entry_highlights = Vec::new();
        let mut scratch_fw: Option<Vec<(usize, [f32; 16])>> = None;
        let mut mask_src = 0u8; // drharro Batch 24: 0 every instance, 1 vis_idx_scratch, 2 cull_idx
        let mut cull_idx: Vec<usize> = Vec::new();
        let mut bound_keys = std::mem::take(&mut self.bound_keys_scratch);
        bound_keys.clear();
        let worlds: &[(usize, [f32; 16])] = if fast_door && (cull.is_some() || frustum_clip.is_some()) {
            // Cull by drawn-window XZ and view frustum BEFORE door_anim so
            // off-screen objects (including looping animated props like bar_patron_turner) never
            // lock bound_key or evaluate skeletal poses/skinning.
            let mut fw = std::mem::take(&mut self.fw_scratch);
            fw.clear();
            let mut vis_idx = std::mem::take(&mut self.vis_idx_scratch);
            vis_idx.clear();
            let mut any_part = false;
            for (idx, &base) in self.base.iter().enumerate() {
                if let Some([x0, z0, x1, z1]) = cull {
                    let (wx, wz) = (base.1[12], base.1[14]);
                    if !(wx >= x0 && wx <= x1 && wz >= z0 && wz <= z1) {
                        continue;
                    }
                }
                if let Some(c) = frustum_clip
                    && !camp_prop_in_clip(&base.1, c)
                {
                    continue;
                }
                fw.push(base);
                vis_idx.push(idx);
                let animated = self.animated_parts.get(idx).is_some_and(Option::is_some);
                let (layers, hide_open) = self.layer_specs.get(idx).copied().unwrap_or(STATIC_LAYER_SPEC);
                let key = if instance_needs_bound_key(animated, &layers, hide_open_on && hide_open) { crate::object_pick::actors::door_anim::bound_key(self.owners[idx]) } else { None };
                bound_keys.push(key);
                any_part |= animated;
            }
            if any_part {
                let entries: Vec<Option<crate::object_pick::actors::door_anim::Entry<'_>>> = vis_idx
                    .iter()
                    .zip(bound_keys.iter())
                    .map(|(&idx, &key)| {
                        let o = self.owners[idx];
                        self.animated_parts[idx].as_ref().map(|(anim, model)| crate::object_pick::actors::door_anim::Entry {
                            instance: o as u64,
                            key,
                            anim,
                            model,
                        })
                    })
                    .collect();
                let (flags, lines) = self.doors.apply_culled(
                    queue,
                    &mut self.models,
                    &mut fw,
                    &entries,
                    crate::object_pick::actors::door_anim::now(),
                    false,
                );
                for l in lines {
                    println!("906 {l}");
                }
                entry_highlights = flags;
            }
            mark_hovered(&mut entry_highlights, vis_idx.iter().map(|&idx| self.owners[idx]), &hovered_presets);
            self.vis_idx_scratch = vis_idx;
            mask_src = 1;
            scratch_fw = Some(fw);
            scratch_fw.as_deref().unwrap()
        } else {
            // Door mode clips (a preset shows the mode of the server object bound to
            // it) and the hover highlight flags (default OFF), before the stage call.
            if highlight || self.animated_parts.iter().any(Option::is_some) {
                for (w, b) in self.worlds.iter_mut().zip(&self.base) {
                    *w = *b;
                }
                let entries: Vec<Option<crate::object_pick::actors::door_anim::Entry<'_>>> = self
                    .animated_parts
                    .iter()
                    .zip(&self.owners)
                    .map(|(p, &o)| p.as_ref().map(|(anim, model)| crate::object_pick::actors::door_anim::Entry { instance: o as u64, key: crate::object_pick::actors::door_anim::bound_key(o), anim, model }))
                    .collect();
                let (flags, lines) = self.doors.apply(queue, &mut self.models, &mut self.worlds, &entries, crate::object_pick::actors::door_anim::now());
                for l in lines {
                    println!("906 {l}");
                }
                entry_highlights = flags;
                mark_hovered(&mut entry_highlights, self.owners.iter().copied(), &hovered_presets);
            }
            if let Some([x0, z0, x1, z1]) = cull {
                let mut fw = std::mem::take(&mut self.fw_scratch);
                fw.clear();
                if entry_highlights.is_empty() {
                    for (j, &entry) in self.worlds.iter().enumerate() {
                        let (wx, wz) = (entry.1[12], entry.1[14]);
                        if wx >= x0 && wx <= x1 && wz >= z0 && wz <= z1 {
                            fw.push(entry);
                            cull_idx.push(j);
                        }
                    }
                } else {
                    let mut ff = Vec::with_capacity(entry_highlights.len());
                    for (j, (entry, flag)) in self.worlds.iter().copied().zip(entry_highlights.into_iter()).enumerate() {
                        let (wx, wz) = (entry.1[12], entry.1[14]);
                        if wx >= x0 && wx <= x1 && wz >= z0 && wz <= z1 {
                            fw.push(entry);
                            cull_idx.push(j);
                            ff.push(flag);
                        }
                    }
                    entry_highlights = ff;
                }
                mask_src = 2;
                scratch_fw = Some(fw);
                scratch_fw.as_deref().unwrap()
            } else {
                &self.worlds
            }
        };
        // drharro Batch 24 (int-z23 merge over loadperf culling): per-instance render-layer masks, positional
        // like `entry_highlights`, so they follow the culled `worlds` subset (vis_idx / XZ cull indices) or every instance.
        self.hidden_doors.clear();
        let mut mask_of = |(entry, j): (usize, usize)| -> u32 {
            let o = self.owners[j];
            let (ml, hide_open) = self.layer_specs.get(j).copied().unwrap_or(STATIC_LAYER_SPEC);
            if !layer_mask_needs_key(&ml, hide_open_on && hide_open) {
                return ml.neutral;
            }
            let key = if mask_src == 1 {
                bound_keys[entry]
            } else {
                crate::object_pick::actors::door_anim::bound_key(o)
            };
            let live_mode = key
                .and_then(crate::object_pick::actors::door_anim::door_mode)
                .unwrap_or(0);
            let animated = self.animated_parts.get(j).is_some_and(Option::is_some);
            if crate::object_pick::hides_all_mesh_in_mode(hide_open_on && hide_open, animated, live_mode) {
                if ml.neutral != 0 && self.lifted.get(j).is_some_and(Option::is_some)
                    && let Some(key) = key
                    && let Some(Some((anim, model))) = self.animated_parts.get(j)
                    && let Some((_, part)) = self.base.get(j)
                {
                    self.hidden_doors.hide(entry, key, Some(o), live_mode, *part, &self.models, anim, model, ml.neutral);
                }
                0
            } else {
                ml.mask_for_mode(live_mode)
            }
        };
        let masks: Vec<u32> = match mask_src {
            1 => self.vis_idx_scratch.iter().copied().enumerate().map(&mut mask_of).collect(),
            2 => cull_idx.iter().copied().enumerate().map(&mut mask_of).collect(),
            _ => (0..self.owners.len()).enumerate().map(mask_of).collect(),
        };
        self.bound_keys_scratch = bound_keys;
        let physics_worlds: Option<Vec<(usize, [f32; 16])>> = if crate::ragdoll::is_enabled() {
            let mut perturbed = Vec::with_capacity(worlds.len());
            crate::ragdoll::with_global_world_mut(|pw| {
                for (entry_i, &(model_idx, mat)) in worlds.iter().enumerate() {
                    let orig_j = match mask_src {
                        1 => self.vis_idx_scratch.get(entry_i).copied().unwrap_or(entry_i),
                        2 => cull_idx.get(entry_i).copied().unwrap_or(entry_i),
                        _ => entry_i,
                    };
                    let owner = self.owners.get(orig_j).copied().unwrap_or(orig_j);
                    let is_animated = self.animated_parts.get(orig_j).is_some_and(Option::is_some);
                    let path = self.models.model_path(model_idx).unwrap_or("");
                    let prop_id = ((owner as u64) << 16) ^ (orig_j as u64);
                    let next_mat = pw.sample_prop_world(prop_id, path, is_animated, &mat);
                    perturbed.push((model_idx, next_mat));
                }
            });
            Some(perturbed)
        } else {
            None
        };
        let stage_worlds = physics_worlds.as_deref().unwrap_or(worlds);
        let stage_res = if stage_worlds.is_empty() && self.models.drawn_last_frame == 0 {
            Ok(())
        } else if own_ring_on() {
            if self.ring.is_none() {
                let windows = own_ring_windows(&self.worlds);
                self.ring = Some(crate::map_terrain::BankRing::new(device, 3, windows)?);
                println!("906 camp object models: own bank ring, {windows} windows x 3 frames (ring; D2R_CAMP_OWNRING=0 = shared model ring)");
            }
            let ring = self.ring.as_mut().expect("camp model ring");
            ring.begin_frame(frame);
            self.shared_frame.clear_keep_cap();
            let models = &mut self.models;
            let shared_frame = &mut self.shared_frame;
            let sb_scratch = &mut self.sb_scratch;
            let res = crate::object_pick::actors::door_anim::with_layer_masks(masks, || crate::object_pick::actors::door_anim::with_highlight(entry_highlights, || {
                models.stage_terrain_with_shared(device, queue, pipeline, ring, bank, windows, terrain, stage_worlds, 1, shared_frame, sb_scratch, true, None)
            })); // clientportal HOOK + drharro Batch 24
            if res.is_ok() {
                ring.flush(queue);
            }
            res
        } else {
            self.shared_frame.clear_keep_cap();
            let models = &mut self.models;
            let shared_frame = &mut self.shared_frame;
            let sb_scratch = &mut self.sb_scratch;
            crate::object_pick::actors::door_anim::with_layer_masks(masks, || crate::object_pick::actors::door_anim::with_highlight(entry_highlights, || {
                models.stage_terrain_with_shared(device, queue, pipeline, shared, bank, windows, terrain, stage_worlds, 1, shared_frame, sb_scratch, true, None)
            })) // clientportal HOOK + drharro Batch 24
        };
        // Keep the staged subset with its owners. `ModelInstances::drawn_last_frame`
        // counts the entries of `worlds` as staged, so the bound objects' boxes (`preset_bounds`, a staged-prefix
        // rule) must walk this list, not the full `self.worlds`: with the frustum cull the Bank sat past the staged
        // prefix and had no box (no hover, no click).
        self.staged_owners.clear();
        self.staged_worlds.clear();
        self.staged_subset = scratch_fw.is_some();
        if let Some(fw) = scratch_fw.as_deref() {
            self.staged_worlds.extend_from_slice(fw);
            let idx: &[usize] = if mask_src == 1 { &self.vis_idx_scratch } else { &cull_idx };
            self.staged_owners.extend(idx.iter().map(|&j| self.owners[j]));
        }
        if let Some(fw) = scratch_fw {
            self.fw_scratch = fw;
        }
        stage_res?;
        let owners = if self.staged_subset { &self.staged_owners } else { &self.owners };
        self.hidden_doors.confirm(&self.models.entry_states, owners, |_, preset| preset);
        let skipped = self.models.skipped_ring_full - before;
        if skipped > 0 && !self.ring_full_said {
            self.ring_full_said = true;
            println!(
                "906 camp object model instances skipped: bank ring full ({skipped} of {} this frame, first time at frame {frame}; counted in skipped_ring_full)",
                self.worlds.len()
            );
        }
        Ok(())
    }
}
/// Bank windows per frame of the camp models' own ring. With `shared_bank` the first instance of a model can stage
/// the shared bank (one window) and every instance stages its root 0 (28 per window); without it an instance stages its
/// whole bank (one window). One window per instance plus one per distinct model holds both cases.
fn own_ring_windows(worlds: &[(usize, [f32; 16])]) -> u32 {
    let models = worlds.iter().map(|w| w.0).collect::<std::collections::BTreeSet<_>>().len();
    (worlds.len() + models).max(1) as u32
}
fn own_ring_on() -> bool {
    std::env::var("D2R_CAMP_OWNRING").map_or(true, |v| v != "0")
}
/// Objects whose model holds one mesh per object mode (combined.timelines switches render layers):
/// (authored model path, render-layer mask drawn). RogueBonfire torso: layer 1, `rogue_bonfirev1Shape`,
/// the mesh of the entity's spawn `ModelDefinitionComponent.visibleLayers = 1` (SOURCE): a collapsed pile
/// of logs leaning into the ring with coals between them. The timelines switch to layer 8
/// (`env_wood_rogue_bonfire_operatingShape`, a square log-cabin stack) in Operating/Opened, but the user's
/// in-game reference (same map seed, fire burning; private, 2026-11-20) shows the layer 1 pile under the
/// flames, so the burning fire does not show layer 8 in the game. Why the switch is not visible there is
/// UNRESOLVED (HYPOTHESIS: the timeline events run on an animated mode transition, not on the mode set
/// at appearance). The fire program keeps object state 1 ([`OBJECT_STATE`]).
const MODE_MESH_MODELS: [(&str, u32); 1] = [("data/hd/objects/env_wood/rogue_bonfire/model/torso.model", 1)];
const MODE_MESH_LABEL: &str = "spawn mesh, render layer 1 (visibleLayers = 1, SOURCE; the in-game reference shows it under the burning fire; the timeline switch to layer 8 in Operating is not shown there, UNRESOLVED)";
/// Deduplicate preset object definitions and load each unique model + PS b4 block
/// once in parallel instead of reading/parsing definitions per instance and loading every model
/// three times serially. `D2R_CAMP_MODELS_FAST=0` keeps the legacy serial path.
pub(crate) fn camp_models_fast_for(v: Option<&str>) -> bool {
    v.map_or(true, |s| s.trim() != "0")
}
pub(crate) fn camp_models_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| camp_models_fast_for(std::env::var("D2R_CAMP_MODELS_FAST").ok().as_deref()))
}

struct CachedObjectDef {
    hd: HdObject,
    poses: Result<Vec<d2r_map::generation::object_pose::ObjectPose>, (String, bool)>,
    anim: Option<std::sync::Arc<d2r_map::generation::object_anim::ObjectAnim>>,
    /// Per drawable `hd.models` entry: `(resolved_path, part_name, load_mask, is_cloth, pos, orient, scale, mode_layers)`.
    resolved: Vec<(String, String, Option<u32>, bool, [f64; 3], [f64; 4], [f64; 3], crate::object_pick::ObjectModeLayers)>,
    /// The parsed definition for `object_lights_from_def`.
    def: Value,
}

fn load_models_fast(repo: &Path, units: &[PresetUnit]) -> Option<CampModels> {
    use crate::map_actor::{InstancedModel, ModelInstances, actor_world};
    let say = |l: String| println!("{l}");
    let extracted = repo.join(".local/extracted");
    let read = |rel: &str| d2r_assets::gamefiles::read_under(&extracted, rel);
    let exists_rel = |rel: &str| -> bool {
        if let Some(g) = d2r_assets::gamefiles::active() {
            if g.contains(rel) {
                return true;
            }
        }
        extracted.join(rel).is_file() || read(rel).is_ok()
    };
    let keys = match read("data/hd/objects/objects.json") {
        Ok(b) => object_keys(&String::from_utf8_lossy(&b)),
        Err(e) => {
            say(format!("906 objects WITHHELD (model placement: objects.json: {e})"));
            return None;
        }
    };
    if let Err(e) = d2r_assets::source::ExtractedFolder::new(extracted.clone()) {
        say(format!("906 objects WITHHELD (model placement: source: {e})"));
        return None;
    }
    if crate::object_pick::actors::door_anim::highlight_on() {
        if let Err(e) = crate::object_pick::actors::door_anim::load_highlight(&mut |p| read(p).map_err(|e| e.to_string())) {
            say(format!("906 door hover highlight WITHHELD ({e})"));
        }
    }
    // 1. Collect unique HD definition paths in first-seen preset unit order.
    let mut unique_defs: Vec<(String, String)> = Vec::new();
    let mut def_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for u in units.iter().filter(|u| u.unit_type == 2) {
        let Some((key, asset)) = u.objects_record.and_then(|r| keys.get(r as usize)) else { continue };
        if asset == "dummy" {
            continue;
        }
        let def_path = format!("data/hd/objects/{asset}/{key}.json");
        if !def_index.contains_key(&def_path) {
            let idx = unique_defs.len();
            def_index.insert(def_path.clone(), idx);
            unique_defs.push((def_path, u.class.clone().unwrap_or_default()));
        }
    }
    // 2. Parse each unique definition, neutral pose, and door_anim once in parallel.
    let def_slots: Vec<std::sync::Mutex<Option<Option<CachedObjectDef>>>> = unique_defs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let def_threads = unique_defs.len().min(8);
    let parse_one = |def_path: &str| -> Option<CachedObjectDef> {
        let bytes = read(def_path).ok()?;
        let def = serde_json::from_slice::<Value>(&bytes).ok()?;
        let hd = hd_object(&def);
        let poses = if !hd.models.iter().any(|m| m.4) {
            match d2r_map::generation::object_pose::neutral_pose(&def, &mut |p| read(p).map_err(|e| e.to_string())) {
                Ok(p) => Ok(p),
                Err(e) => {
                    let absent = hd.models.iter().any(|(f, ..)| {
                        let lod0 = format!("{}_lod0.model", f.trim_end_matches(".model"));
                        !exists_rel(f) && !exists_rel(&lod0) && (e.contains(f.as_str()) || e.contains(lod0.as_str()))
                    });
                    Err((e, absent))
                }
            }
        } else {
            Ok(Vec::new())
        };
        let anim = crate::object_pick::actors::door_anim::anim(def_path, &def, &mut |p| read(p).map_err(|e| e.to_string()));
        let resolved = hd
            .models
            .iter()
            // drharro Batch 24 (ported to the fast loader at int-z23): skip `visibleLayers == 0` entries; the
            // first drawable entry gets the per-mode timeline layers, later ones their constant authored mask.
            .filter(|m| m.5 != Some(0))
            .enumerate()
            .map(|(drawable_idx, (file, pos, orient, scale, is_cloth, vis_layers))| {
                let part_name = file.rsplit('/').next().unwrap_or(file).to_string();
                let mode_layers = if drawable_idx == 0 {
                    if let Some(base) = vis_layers {
                        crate::object_pick::mode_timeline_layers(def_path, hd.state_machine.as_deref(), *base, &mut |p| read(p).map_err(|e| e.to_string()))
                    } else {
                        let fallback = MODE_MESH_MODELS.iter().find(|(m, _)| *m == file.to_ascii_lowercase()).map_or(u32::MAX, |(_, k)| *k);
                        crate::object_pick::ObjectModeLayers::constant(fallback)
                    }
                } else {
                    crate::object_pick::ObjectModeLayers::constant(vis_layers.unwrap_or(u32::MAX))
                };
                let load_mask = if vis_layers.is_some() || MODE_MESH_MODELS.iter().any(|(m, _)| *m == file.to_ascii_lowercase()) {
                    Some(mode_layers.union_mask())
                } else {
                    None
                };
                let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
                let path = if exists_rel(file) { file.clone() } else { lod0 };
                (path, part_name, load_mask, *is_cloth, *pos, *orient, *scale, mode_layers)
            })
            .collect();
        Some(CachedObjectDef { hd, poses, anim, resolved, def })
    };
    if def_threads > 1 {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..def_threads {
                let unique_defs = &unique_defs;
                let def_slots = &def_slots;
                let next = &next;
                let parse_one = &parse_one;
                let _ = std::thread::Builder::new().name("camp-def".into()).spawn_scoped(sc, move || {
                    loop {
                        let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((def_path, _)) = unique_defs.get(idx) else { break };
                        let parsed = parse_one(def_path);
                        *def_slots[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(parsed);
                    }
                });
            }
        });
    }
    let parsed_defs: Vec<Option<CachedObjectDef>> = unique_defs
        .iter()
        .zip(def_slots)
        .map(|((def_path, _), slot)| match slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
            Some(v) => v,
            None => parse_one(def_path),
        })
        .collect();

    // 3. Deterministic merge of neutral poses, cloth/layer metadata, and unique sorted model specs.
    let mut posed = crate::map_actor::Posed::new();
    let mut neutral: Vec<String> = Vec::new();
    let mut unique_models: BTreeMap<String, (bool, Option<u32>)> = BTreeMap::new();
    for ((_, class), parsed) in unique_defs.iter().zip(&parsed_defs) {
        let Some(c) = parsed else { continue };
        match &c.poses {
            Ok(poses) => {
                for p in poses {
                    for m in &p.meshes {
                        posed.insert((p.model.clone(), m.index), m.rows.bytes.clone());
                    }
                    if !neutral.contains(&p.model) {
                        neutral.push(p.model.clone());
                    }
                }
            }
            Err((e, absent)) if !*absent => {
                say(format!("906 object {class}: Neutral pose not built ({e}); skinned meshes stay refused"));
            }
            _ => {}
        }
        for (path, _, load_mask, is_cloth, ..) in &c.resolved {
            // drharro Batch 24: union render-layer mask per loaded model path (None = unrestricted).
            match unique_models.entry(path.clone()) {
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert((*is_cloth, *load_mask));
                }
                std::collections::btree_map::Entry::Occupied(mut o) => {
                    let e = o.get_mut();
                    e.0 |= *is_cloth;
                    e.1 = match (e.1, *load_mask) {
                        (Some(a), Some(b)) => Some(a | b),
                        _ => None,
                    };
                }
            }
        }
    }

    // 4. Load each unique model + PS b4 scalar blocks ONCE in parallel (sorted by path).
    let apply_emissive = std::env::var("D2R_EMISSIVE").as_deref() != Ok("0");
    let union_masks: BTreeMap<String, Option<u32>> = unique_models.iter().map(|(p, (_, m))| (p.clone(), *m)).collect();
    let model_jobs: Vec<(String, bool, Option<u32>)> = unique_models.into_iter().map(|(p, (c, m))| (p, c, m)).collect();
    let model_slots: Vec<std::sync::Mutex<Option<Result<(InstancedModel, Vec<String>), String>>>> = model_jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let model_threads = model_jobs.len().min(8);
    if model_threads > 1 {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..model_threads {
                let model_jobs = &model_jobs;
                let model_slots = &model_slots;
                let next = &next;
                let extracted = &extracted;
                let posed = &posed;
                let _ = std::thread::Builder::new().name("camp-model".into()).spawn_scoped(sc, move || {
                    let mut worker_src = match d2r_assets::source::ExtractedFolder::new(extracted.clone()) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    loop {
                        let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((path, is_cloth, mode_mask)) = model_jobs.get(idx) else { break };
                        let r = ModelInstances::load_one_with_blocks(&mut worker_src, path, *is_cloth, posed, *mode_mask, apply_emissive).map_err(|e| e.to_string());
                        *model_slots[idx].lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
                    }
                });
            }
        });
    }
    let mut fallback_src = d2r_assets::source::ExtractedFolder::new(extracted.clone()).ok();
    let mut loaded_map: BTreeMap<String, Result<(InstancedModel, Vec<String>), String>> = BTreeMap::new();
    for ((path, is_cloth, mode_mask), slot) in model_jobs.into_iter().zip(model_slots) {
        let r = match slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
            Some(r) => r,
            None => match fallback_src.as_mut() {
                Some(src) => ModelInstances::load_one_with_blocks(src, &path, is_cloth, &posed, mode_mask, apply_emissive).map_err(|e| e.to_string()),
                None => Err("source unavailable".into()),
            },
        };
        loaded_map.insert(path, r);
    }

    // 5. Walk preset units in original order to assemble parts and reports identically to legacy `load_models`.
    let mut parts: Vec<(String, [f32; 16], String)> = Vec::new();
    let mut part_owner: Vec<usize> = Vec::new();
    let mut object_roots = BTreeMap::new();
    let mut part_anim: Vec<Option<(std::sync::Arc<d2r_map::generation::object_anim::ObjectAnim>, String)>> = Vec::new();
    let mut withheld: BTreeMap<String, usize> = BTreeMap::new();
    let mut cloth: Vec<String> = Vec::new();
    let mut layers: Vec<(String, u32)> = Vec::new();
    let mut part_layer_specs: Vec<(crate::object_pick::ObjectModeLayers, bool)> = Vec::new();
    // Authored `PointLightDefinitionComponent`s from placed object JSONs.
    let mut object_lights: Vec<super::CampLight> = Vec::new();
    for (i, u) in units.iter().enumerate().filter(|(_, u)| u.unit_type == 2) {
        let class = u.class.clone().unwrap_or_default();
        let Some((key, asset)) = u.objects_record.and_then(|r| keys.get(r as usize)) else { continue };
        if asset == "dummy" {
            continue;
        }
        let def_path = format!("data/hd/objects/{asset}/{key}.json");
        let Some(c) = def_index.get(&def_path).and_then(|&idx| parsed_defs[idx].as_ref()) else {
            *withheld.entry(format!("{class} (HD definition unreadable)")).or_default() += 1;
            continue;
        };
        // Systemic UnitRootComponent doNotInheritRotation rule (`object_pick::applied_root_rotation_rule`)
        // + Batch 17 systemic root & part scale (`object_pick::object_scale_on`), matching `load_models`.
        let base_root = match actor_world(
            crate::object_pick::applied_root_rotation_rule(&def_path, c.hd.do_not_inherit_rotation, c.hd.q.map(|v| v as f32)),
            0.0,
            [u.hd[0] as f32, 0.0, u.hd[1] as f32],
        ) {
            Ok(r) => r,
            Err(e) => {
                *withheld.entry(format!("{class} (root world: {e})")).or_default() += 1;
                continue;
            }
        };
        let apply_scale = crate::object_pick::object_scale_on();
        let r_scale = if apply_scale { c.hd.root_scale.map(|v| v as f32) } else { [1., 1., 1.] };
        let root = if c.hd.root_pos == [0.; 3] && r_scale == [1., 1., 1.] {
            base_root
        } else {
            let rl = d2r_animation::Transform {
                flags: 7,
                translation: c.hd.root_pos.map(|v| v as f32),
                rotation: [0., 0., 0., 1.],
                scale: [r_scale[0], 0., 0., 0., r_scale[1], 0., 0., 0., r_scale[2]],
            };
            match d2r_animation::compose(&rl) {
                Ok(m) => d2r_animation::multiply(&m, &base_root),
                Err(e) => {
                    *withheld.entry(format!("{class} (root transform: {e})")).or_default() += 1;
                    continue;
                }
            }
        };
        if u.objects_record.is_some() {
            object_roots.insert(i, root);
        }
        object_lights.extend(super::object_lights_from_def(&c.def, &root, &class));
        for (path, part_name, _, is_cloth, pos, orient, scale, mode_layers) in &c.resolved {
            if let Some(k) = union_masks.get(path).copied().flatten() {
                if !layers.iter().any(|(p, _)| p == path) {
                    layers.push((path.clone(), k));
                }
            }
            if *is_cloth && !cloth.contains(path) {
                cloth.push(path.clone());
            }
            if let Some(Err(e)) = loaded_map.get(path) {
                *withheld.entry(format!("{class} {part_name} ({e})")).or_default() += 1;
                continue;
            }
            let s = if apply_scale { scale.map(|v| v as f32) } else { [1., 1., 1.] };
            let local = d2r_animation::Transform {
                flags: 7,
                translation: pos.map(|v| v as f32),
                rotation: orient.map(|v| v as f32),
                scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
            };
            match d2r_animation::compose(&local) {
                Ok(m) => {
                    part_anim.push(c.anim.clone().map(|a| (a, path.clone())));
                    parts.push((path.clone(), d2r_animation::multiply(&m, &root), format!("{class}@presetUnits[{i}] {part_name}")));
                    part_owner.push(i);
                    part_layer_specs.push((*mode_layers, c.hd.hide_all_mesh_when_opened));
                }
                Err(e) => *withheld.entry(format!("{class} {part_name} (part transform: {e})")).or_default() += 1,
            }
        }
    }
    for (what, n) in &withheld {
        say(format!("906 object {what} x{n} WITHHELD (model placement)"));
    }
    if parts.is_empty() {
        say("906 objects: no model placed".into());
        return None;
    }
    let mut paths: Vec<String> = parts.iter().map(|p| p.0.clone()).collect();
    paths.sort();
    paths.dedup();
    let mut loaded_models: Vec<InstancedModel> = Vec::with_capacity(paths.len());
    let mut emissive_lines: Vec<String> = Vec::new();
    for p in &paths {
        match loaded_map.remove(p) {
            Some(Ok((m, lines))) => {
                loaded_models.push(m);
                emissive_lines.extend(lines);
            }
            Some(Err(e)) => {
                say(format!("906 objects WITHHELD (model placement: {e})"));
                return None;
            }
            None => {
                say(format!("906 objects WITHHELD (model placement: missing loaded model {p})"));
                return None;
            }
        }
    }
    let models = ModelInstances::from_loaded_models(loaded_models);
    if !apply_emissive {
        say("906 object material blocks OFF (D2R_EMISSIVE=0): PS b4 zero".into());
    } else {
        say(format!(
            "906 object material blocks: {} groups with a nonzero PS b4 (original scalar block; the map window producer still zero-fills b4, UNRESOLVED there)",
            emissive_lines.iter().filter(|l| !l.contains("WITHHELD")).count()
        ));
        for l in emissive_lines {
            say(format!("906 object material block {l}"));
        }
    }
    let (worlds, owners): (Vec<(usize, [f32; 16])>, Vec<usize>) = parts.iter().zip(&part_owner).filter_map(|((p, w, _), &o)| models.index(p).map(|i| ((i, *w), o))).unzip();
    let presets = crate::object_pick::preset_objects(units, Some(&owners));
    let animated_parts: Vec<_> = parts.iter().zip(&part_anim).filter(|((p, _, _), _)| models.index(p).is_some()).map(|(_, a)| a.clone()).collect();
    let layer_specs: Vec<_> = parts.iter().zip(&part_layer_specs).filter(|((p, _, _), _)| models.index(p).is_some()).map(|(_, s)| *s).collect();
    let base: Vec<(usize, [f32; 16])> = worlds.clone();
    let mut per: BTreeMap<String, usize> = BTreeMap::new();
    for (p, _, _) in &parts {
        *per.entry(p.clone()).or_default() += 1;
    }
    for (p, n) in &per {
        let pose = if cloth.contains(p) {
            "; cloth entity: bind pose (authored rows); cloth simulation / wind WITHHELD (UNRESOLVED); driver section not drawn (HYPOTHESIS: simulation proxy)".to_string()
        } else if layers.iter().any(|(q, _)| q == p) {
            format!("; {MODE_MESH_LABEL}")
        } else if neutral.contains(p) {
            format!("; {}", d2r_map::generation::object_pose::NEUTRAL_LABEL)
        } else {
            String::new()
        };
        say(format!("906 object model {p} x{n} placed (HYPOTHESIS: y 0, root = rotationOverride with heading 0, part transform * root){pose}"));
    }
    for (p, w, label) in parts.iter().filter(|(p, _, _)| p.contains("/env_water/")) {
        say(format!("906 object water {label} {p} at plan HD [{:.1}, {:.1}, {:.1}]", w[12], w[13], w[14]));
    }
    let grounds: Vec<[f32; 2]> = owners.iter().map(|&o| units.get(o).map_or([0.; 2], |u| [u.hd[0] as f32, u.hd[1] as f32])).collect();
    let lifted = vec![None; grounds.len()];
    Some(CampModels { models, worlds, owners, object_roots, presets, hidden_doors: Default::default(), ring: None, ring_full_said: false, base, animated_parts, layer_specs, doors: Default::default(), grounds, lifted, owner_lifted: BTreeMap::new(), floor_snap: None, wait: 0, fw_scratch: Vec::new(), vis_idx_scratch: Vec::new(), bound_keys_scratch: Vec::new(), shared_frame: Default::default(), sb_scratch: Vec::new(), staged_worlds: Vec::new(), staged_owners: Vec::new(), staged_subset: false, object_lights })
}

/// HYPOTHESES (console): root = `actor_world(rotationOverride, yaw 0, [x, 0, z])` (object heading
/// and ground height UNRESOLVED); part world = part TransformDefinition * root (diablo reading of
/// the entity hierarchy, unverified on GPU); `<path>_lod0.model` when the authored path is absent.
pub fn load_models(repo: &Path, units: &[PresetUnit]) -> Option<CampModels> {
    if camp_models_fast_on() {
        return load_models_fast(repo, units);
    }
    use crate::map_actor::{ModelInstances, actor_world};
    let say = |l: String| println!("{l}");
    let extracted = repo.join(".local/extracted");
    let read = |rel: &str| d2r_assets::gamefiles::read_under(&extracted, rel);
    let keys = match read("data/hd/objects/objects.json") {
        Ok(b) => object_keys(&String::from_utf8_lossy(&b)),
        Err(e) => {
            say(format!("906 objects WITHHELD (model placement: objects.json: {e})"));
            return None;
        }
    };
    let mut src = match d2r_assets::source::ExtractedFolder::new(extracted.clone()) {
        Ok(s) => s,
        Err(e) => {
            say(format!("906 objects WITHHELD (model placement: source: {e})"));
            return None;
        }
    };
    // (resolved path, world, label)
    let mut parts: Vec<(String, [f32; 16], String)> = Vec::new();
    // The preset unit index of each `parts` entry (same order).
    let mut part_owner: Vec<usize> = Vec::new();
    let mut object_roots = BTreeMap::new();
    // The mode clips and loaded model path of each `parts` entry (same order).
    let mut part_anim: Vec<Option<(std::sync::Arc<d2r_map::generation::object_anim::ObjectAnim>, String)>> = Vec::new();
    // Per-entry `(ObjectModeLayers, hide_all_mesh_when_opened)` parallel to `parts`.
    let mut part_layer_specs: Vec<(crate::object_pick::ObjectModeLayers, bool)> = Vec::new();
    // Authored `PointLightDefinitionComponent`s from placed object JSONs.
    let mut object_lights: Vec<super::CampLight> = Vec::new();
    if crate::object_pick::actors::door_anim::highlight_on() {
        if let Err(e) = crate::object_pick::actors::door_anim::load_highlight(&mut |p| read(p).map_err(|e| e.to_string())) {
            say(format!("906 door hover highlight WITHHELD ({e})"));
        }
    }
    let mut verdict: BTreeMap<(String, Option<u32>), Result<(), String>> = BTreeMap::new();
    let mut withheld: BTreeMap<String, usize> = BTreeMap::new();
    // Models of entities with a PhysicsClothDefinitionComponent (bind pose, authored rows).
    let mut cloth: Vec<String> = Vec::new();
    // Union render-layer mask per loaded model path across all preset definitions
    // (None = unrestricted); per-instance filtering runs at stage/record via `layer_specs`.
    let mut layers_map: BTreeMap<String, Option<u32>> = BTreeMap::new();
    // Skinned meshes of non-cloth objects posed on the CPU by their Neutral mode clip
    // (object_pose; HYPOTHESIS default state, spawn mode UNRESOLVED), per definition file.
    let mut posed = crate::map_actor::Posed::new();
    let mut neutral: Vec<String> = Vec::new();
    let mut posed_defs: BTreeMap<String, Result<(), String>> = BTreeMap::new();
    for (i, u) in units.iter().enumerate().filter(|(_, u)| u.unit_type == 2) {
        let class = u.class.clone().unwrap_or_default();
        let Some((key, asset)) = u.objects_record.and_then(|r| keys.get(r as usize)) else { continue };
        if asset == "dummy" {
            continue;
        }
        let def_path = format!("data/hd/objects/{asset}/{key}.json");
        let Ok(def) = read(&def_path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())) else {
            *withheld.entry(format!("{class} (HD definition unreadable)")).or_default() += 1;
            continue;
        };
        let hd = hd_object(&def);
        if !hd.models.iter().any(|m| m.4) {
            let first = !posed_defs.contains_key(&def_path);
            let r = posed_defs.entry(def_path.clone()).or_insert_with(|| {
                let poses = d2r_map::generation::object_pose::neutral_pose(&def, &mut |p| read(p).map_err(|e| e.to_string()))?;
                for p in poses {
                    for m in p.meshes {
                        posed.insert((p.model.clone(), m.index), m.rows.bytes);
                    }
                    if !neutral.contains(&p.model) {
                        neutral.push(p.model);
                    }
                }
                Ok(())
            });
            // Once per definition, and not for a part absent from the game storage: that part
            // already prints its own WITHHELD (model placement) line below.
            let absent = |e: &str| {
                hd.models.iter().any(|(f, ..)| {
                    let lod0 = format!("{}_lod0.model", f.trim_end_matches(".model"));
                    read(f).is_err() && read(&lod0).is_err() && (e.contains(f.as_str()) || e.contains(lod0.as_str()))
                })
            };
            match r {
                Err(e) if first && !absent(e) => say(format!("906 object {class}: Neutral pose not built ({e}); skinned meshes stay refused")),
                _ => {}
            }
        }
        let anim = crate::object_pick::actors::door_anim::anim(&def_path, &def, &mut |p| read(p).map_err(|e| e.to_string()));
        // Systemic UnitRootComponent doNotInheritRotation rule (`object_pick::applied_root_rotation_rule`).
        let base_root = match actor_world(crate::object_pick::applied_root_rotation_rule(&def_path, hd.do_not_inherit_rotation, hd.q.map(|v| v as f32)), 0.0, [u.hd[0] as f32, 0.0, u.hd[1] as f32]) {
            Ok(r) => r,
            Err(e) => {
                *withheld.entry(format!("{class} (root world: {e})")).or_default() += 1;
                continue;
            }
        };
        let apply_scale = crate::object_pick::object_scale_on();
        let r_scale = if apply_scale { hd.root_scale.map(|v| v as f32) } else { [1., 1., 1.] };
        let root = if hd.root_pos == [0.; 3] && r_scale == [1., 1., 1.] {
            base_root
        } else {
            let rl = d2r_animation::Transform {
                flags: 7,
                translation: hd.root_pos.map(|v| v as f32),
                rotation: [0., 0., 0., 1.],
                scale: [r_scale[0], 0., 0., 0., r_scale[1], 0., 0., 0., r_scale[2]],
            };
            match d2r_animation::compose(&rl) {
                Ok(m) => d2r_animation::multiply(&m, &base_root),
                Err(e) => {
                    *withheld.entry(format!("{class} (root transform: {e})")).or_default() += 1;
                    continue;
                }
            }
        };
        if u.objects_record.is_some() {
            object_roots.insert(i, root);
        }
        object_lights.extend(super::object_lights_from_def(&def, &root, &class));
        let mut drawable_idx = 0usize;
        for (file, pos, orient, scale, is_cloth, vis_layers) in &hd.models {
            if *vis_layers == Some(0) {
                continue;
            }
            let part_name = file.rsplit('/').next().unwrap_or(file).to_string();
            let mode_layers = if drawable_idx == 0 {
                if let Some(base) = vis_layers {
                    crate::object_pick::mode_timeline_layers(&def_path, hd.state_machine.as_deref(), *base, &mut |p| read(p).map_err(|e| e.to_string()))
                } else {
                    let fallback = MODE_MESH_MODELS.iter().find(|(m, _)| *m == file.to_ascii_lowercase()).map_or(u32::MAX, |(_, k)| *k);
                    crate::object_pick::ObjectModeLayers::constant(fallback)
                }
            } else {
                crate::object_pick::ObjectModeLayers::constant(vis_layers.unwrap_or(u32::MAX))
            };
            drawable_idx += 1;
            let load_mask = if vis_layers.is_some() || MODE_MESH_MODELS.iter().any(|(m, _)| *m == file.to_ascii_lowercase()) {
                Some(mode_layers.union_mask())
            } else {
                None
            };
            let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
            let path = if read(file).is_ok() { file.clone() } else { lod0 };
            let own: Vec<(&str, u32)> = load_mask.map(|k| (path.as_str(), k)).into_iter().collect();
            if *is_cloth && !cloth.contains(&path) {
                cloth.push(path.clone());
            }
            let bind: &[&str] = if *is_cloth { &[path.as_str()] } else { &[] };
            let ok = verdict
                .entry((path.clone(), load_mask))
                .or_insert_with(|| ModelInstances::load_layers(&mut src, &[path.as_str()], bind, &posed, &own).map(|_| ()).map_err(|e| e.to_string()))
                .clone();
            if let Err(e) = ok {
                *withheld.entry(format!("{class} {part_name} ({e})")).or_default() += 1;
                continue;
            }
            layers_map
                .entry(path.clone())
                .and_modify(|prev| {
                    *prev = match (*prev, load_mask) {
                        (Some(a), Some(b)) => Some(a | b),
                        _ => None,
                    };
                })
                .or_insert(load_mask);
            let s = if apply_scale { scale.map(|v| v as f32) } else { [1., 1., 1.] };
            let local = d2r_animation::Transform {
                flags: 7,
                translation: pos.map(|v| v as f32),
                rotation: orient.map(|v| v as f32),
                scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
            };
            match d2r_animation::compose(&local) {
                Ok(m) => {
                    part_anim.push(anim.clone().map(|a| (a, path.clone())));
                    part_layer_specs.push((mode_layers, hd.hide_all_mesh_when_opened));
                    parts.push((path, d2r_animation::multiply(&m, &root), format!("{class}@presetUnits[{i}] {part_name}")));
                    part_owner.push(i);
                }
                Err(e) => *withheld.entry(format!("{class} {part_name} (part transform: {e})")).or_default() += 1,
            }
        }
    }
    for (what, n) in &withheld {
        say(format!("906 object {what} x{n} WITHHELD (model placement)"));
    }
    if parts.is_empty() {
        say("906 objects: no model placed".into());
        return None;
    }
    let mut paths: Vec<&str> = parts.iter().map(|p| p.0.as_str()).collect();
    let layers: Vec<(String, u32)> = layers_map.into_iter().filter_map(|(p, m)| m.map(|k| (p, k))).collect();
    let layer_refs: Vec<(&str, u32)> = layers.iter().map(|(p, m)| (p.as_str(), *m)).collect();
    paths.sort();
    paths.dedup();
    let cloth_paths: Vec<&str> = cloth.iter().map(String::as_str).collect();
    let mut models = match ModelInstances::load_layers(&mut src, &paths, &cloth_paths, &posed, &layer_refs) {
        Ok(m) => m,
        Err(e) => {
            say(format!("906 objects WITHHELD (model placement: {e})"));
            return None;
        }
    };
    // Each group's original material scalar block as PS b4 (EmissiveIntensity: the bonfire
    // embers). D2R_EMISSIVE=0 keeps the zeroed donor b4.
    if std::env::var("D2R_EMISSIVE").as_deref() == Ok("0") {
        say("906 object material blocks OFF (D2R_EMISSIVE=0): PS b4 zero".into());
    } else {
        match models.apply_material_blocks(&mut src) {
            Ok(lines) => {
                say(format!("906 object material blocks: {} groups with a nonzero PS b4 (original scalar block; the map window producer still zero-fills b4, UNRESOLVED there)", lines.iter().filter(|l| !l.contains("WITHHELD")).count()));
                for l in lines {
                    say(format!("906 object material block {l}"));
                }
            }
            Err(e) => say(format!("906 object material blocks WITHHELD ({e})")),
        }
    }
    // The owner list is filtered with the same lookup as `worlds`, so both keep one order.
    let (worlds, owners): (Vec<(usize, [f32; 16])>, Vec<usize>) = parts.iter().zip(&part_owner).filter_map(|((p, w, _), &o)| models.index(p).map(|i| ((i, *w), o))).unzip();
    let presets = crate::object_pick::preset_objects(units, Some(&owners));
    // Filtered with the same lookup as `worlds`.
    let animated_parts: Vec<_> = parts.iter().zip(&part_anim).filter(|((p, _, _), _)| models.index(p).is_some()).map(|(_, a)| a.clone()).collect();
    let layer_specs: Vec<_> = parts.iter().zip(&part_layer_specs).filter(|((p, _, _), _)| models.index(p).is_some()).map(|(_, s)| *s).collect();
    let base: Vec<(usize, [f32; 16])> = worlds.clone();
    let mut per: BTreeMap<String, usize> = BTreeMap::new();
    for (p, _, _) in &parts {
        *per.entry(p.clone()).or_default() += 1;
    }
    for (p, n) in &per {
        let pose = if cloth.contains(p) {
            "; cloth entity: bind pose (authored rows); cloth simulation / wind WITHHELD (UNRESOLVED); driver section not drawn (HYPOTHESIS: simulation proxy)".to_string()
        } else if layers.iter().any(|(q, _)| q == p) {
            format!("; {MODE_MESH_LABEL}")
        } else if neutral.contains(p) {
            format!("; {}", d2r_map::generation::object_pose::NEUTRAL_LABEL)
        } else {
            String::new()
        };
        say(format!("906 object model {p} x{n} placed (HYPOTHESIS: y 0, root = rotationOverride with heading 0, part transform * root){pose}"));
    }
    // The plan HD points of the water objects, to route the test driver there.
    for (p, w, label) in parts.iter().filter(|(p, _, _)| p.contains("/env_water/")) {
        say(format!("906 object water {label} {p} at plan HD [{:.1}, {:.1}, {:.1}]", w[12], w[13], w[14]));
    }
    let grounds: Vec<[f32; 2]> = owners.iter().map(|&o| units.get(o).map_or([0.; 2], |u| [u.hd[0] as f32, u.hd[1] as f32])).collect();
    let lifted = vec![None; grounds.len()];
    Some(CampModels { models, worlds, owners, object_roots, presets, hidden_doors: Default::default(), ring: None, ring_full_said: false, base, animated_parts, layer_specs, doors: Default::default(), grounds, lifted, owner_lifted: BTreeMap::new(), floor_snap: None, wait: 0, fw_scratch: Vec::new(), vis_idx_scratch: Vec::new(), bound_keys_scratch: Vec::new(), shared_frame: Default::default(), sb_scratch: Vec::new(), staged_worlds: Vec::new(), staged_owners: Vec::new(), staged_subset: false, object_lights })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lone preset (the Staff of Kings chest of Maggot Lair level 3) needs a window for its shared bank and one for
    /// its root; whole banks need one per instance.
    #[test]
    fn own_ring_holds_shared_banks_and_roots() {
        let worlds = |models: &[usize]| models.iter().map(|&m| (m, [0f32; 16])).collect::<Vec<_>>();
        assert_eq!(own_ring_windows(&[]), 1);
        assert_eq!(own_ring_windows(&worlds(&[0])), 2);
        for (case, models) in [(worlds(&[0, 1, 2]), 3), (worlds(&[0, 0, 0, 1]), 2), (worlds(&[0; 40]), 1)] {
            let n = own_ring_windows(&case) as usize;
            assert!(n >= models + case.len().div_ceil(28) && n >= case.len(), "{} instances: {n} windows", case.len());
        }
    }

    #[test]
    fn camp_models_fast_gate() {
        assert!(camp_models_fast_for(None));
        assert!(camp_models_fast_for(Some("1")));
        assert!(!camp_models_fast_for(Some("0")));
        assert!(!camp_models_fast_for(Some(" 0 ")));
    }

    #[test]
    fn bound_key_is_needed_only_for_animated_parts_or_key_dependent_layer_masks() {
        use crate::object_pick::{hides_all_mesh_in_mode, ObjectModeLayers};
        let flat = ObjectModeLayers::constant(0b11);
        assert!(!instance_needs_bound_key(false, &flat, false));
        assert!(instance_needs_bound_key(true, &flat, false));
        assert!(instance_needs_bound_key(false, &flat, true));
        let (layers, hide_open) = STATIC_LAYER_SPEC;
        assert!(!instance_needs_bound_key(false, &layers, hide_open));
        let varied = [
            ObjectModeLayers { operating: 0b01, ..flat },
            ObjectModeLayers { opened: 0b01, ..flat },
            ObjectModeLayers { neutral: 0b01, ..flat },
            ObjectModeLayers { special: [0b11, 0b11, 0b01, 0b11, 0b11], ..flat },
            ObjectModeLayers { special: [0b01, 0b11, 0b11, 0b11, 0b11], ..flat },
            ObjectModeLayers { special: [0b11, 0b11, 0b11, 0b11, 0b01], ..flat },
        ];
        for layers in varied {
            assert!(instance_needs_bound_key(false, &layers, false), "{layers:?}");
        }
        // A skipped instance resolves to the neutral mask and stays drawn in every mode, so its key cannot matter.
        for mode in 0..=7u8 {
            assert_eq!(flat.mask_for_mode(mode), flat.neutral);
            assert!(!hides_all_mesh_in_mode(false, false, mode));
            assert!(!hides_all_mesh_in_mode(false, true, mode));
        }
    }

    #[test]
    fn hover_highlight_marks_only_owners_bound_to_the_hovered_key() {
        let owners = [4usize, 9, 12, 9];
        let mut flags = Vec::new();
        mark_hovered(&mut flags, owners.iter().copied(), &[]);
        assert!(flags.is_empty(), "no hover leaves the flags empty (all false)");
        mark_hovered(&mut flags, owners.iter().copied(), &[9]);
        assert_eq!(flags, [false, true, false, true]);
        let mut animated = vec![true, false, false, false];
        mark_hovered(&mut animated, owners.iter().copied(), &[12]);
        assert_eq!(animated, [true, false, true, false], "animated flags are kept");
    }

    #[test]
    fn skips_live_act4_and_act5_quest_objects_from_static_camp_bake() {
        for rec in [342, 376, 392, 393, 394, 395, 396, 546, 558, 563, 565, 566] {
            assert!(is_live_quest_object(rec), "expected record {rec} to defer to object_fx");
        }
        assert!(!is_live_quest_object(1));
        assert!(!is_live_quest_object(119));
    }

    /// Installed-game CPU check of the six programs omitted from Cold Plains window 208-32.
    #[test]
    #[ignore = "requires installed D2R data and a writable prepared cache"]
    fn cold_plains_programs_load_with_enabled_records() {
        let game = d2r_assets::gamefiles::require();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let added = [
            "1137firesmall", "1137firemedium", "1137firelarge",
            "1137beamhorizontal", "1137beamvertical", "1137tristramfirewall",
        ];
        let mut failures = Vec::new();
        for key in added {
            let (source, _, is_object) = PROGRAMS.iter().find(|(_, k, _)| *k == key).unwrap();
            let program = d2r_particles::pvm::EffectProgram::bind(&game.read(source).unwrap()).unwrap();
            let operating: Vec<_> = program.routes.iter().filter(|r| r.channel == "__e_Operating")
                .map(|r| r.target).collect();
            let operated: Vec<_> = program.routes.iter().filter(|r| r.channel == "__e_Operated")
                .map(|r| r.target).collect();
            let mut capsule = Vec::new();
            for (li, layer) in program.layers.iter().enumerate() {
                for ri in 0..layer.renderers.len() {
                    let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64).unwrap();
                    if props.get("General.BillboardingMode") == Some(&4) {
                        capsule.push((li, ri));
                    }
                }
            }
            println!("{key}: Operating {operating:?}, Operated {operated:?}, capsules {capsule:?}");
            assert_eq!(CAPSULE_PROGRAMS.contains(&key), !capsule.is_empty(), "{key}");
            if *is_object {
                let size = key.strip_prefix("1137fire").unwrap();
                let path = format!("data/hd/objects/vfx_only/fire_{size}.json");
                let def = serde_json::from_slice(&game.read(&path).unwrap()).unwrap();
                let object = hd_object(&def);
                assert_eq!(object.q.map(|v| v as f32), OWNER_Q);
                assert_eq!(object.vfx.len(), 1);
                assert_eq!(object.vfx[0].1, *source);
                assert_eq!(object_state(key), 2);
            }
        }
        for lit in [false, true] {
            let mut catalogue = Catalogue { effects: BTreeMap::new() };
            extend_catalogue(&mut catalogue, &repo, lit);
            let specs = specs(lit);
            for key in added {
                let spec = specs.iter().find(|s| s.key == key).unwrap();
                let Some(effect) = catalogue.effects.get(&spec.source) else {
                    failures.push(format!("{key} (lit={lit}): missing from catalogue"));
                    continue;
                };
                assert_eq!(effect.direct_pvm.is_some(), direct_pvm_on(), "{key} (lit={lit})");
                let active = if effect.direct_pvm.is_some() {
                    // Direct records are templates with empty stores. Count distinct templates that
                    // produce enabled draws over the same 60 Hz capture as the prepared program.
                    let native = crate::map_particles::native_particles::NativeEffect::load(game.mirror(), effect.clone()).unwrap();
                    let mut inst = d2r_particles::pvm::EffectInstance::new(native.program.clone(), spec.sim.clone()).unwrap();
                    let mut seen = vec![false; effect.records.len()];
                    for frame in 0..spec.frames {
                        inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{key} (lit={lit}) tick {frame}: {e:?}"));
                        let draws = native.frames_indexed(&inst).unwrap_or_else(|e| panic!("{key} (lit={lit}) frame {frame}: {e:?}"));
                        for (index, draw) in draws {
                            assert_ne!(draw.sample[304..308], [0; 4], "{key} disabled draw at frame {frame}");
                            seen[index] = true;
                        }
                    }
                    seen.into_iter().filter(|&enabled| enabled).count()
                } else {
                    effect.records.iter().filter(|r| (0..r.store.frames()).any(|f| r.enabled(f))).count()
                };
                println!("{key} (lit={lit}): {active}/{} active records", effect.records.len());
                if active == 0 {
                    failures.push(format!("{key} (lit={lit}): no active records"));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// D2R_CAMP_ENTRY = a prepared camp-fire entry folder: records the renderer refuses, per program.
    #[test]
    #[ignore]
    fn renderer_refused_records() {
        let Ok(dir) = std::env::var("D2R_CAMP_ENTRY") else { return };
        let dir = std::path::PathBuf::from(dir);
        for (_, key, _) in PROGRAMS {
            let bundle = dir.join("bundles").join(format!("fx-{key}"));
            if let Ok(e) = ParticleEffect::load(key, &bundle, &dir) {
                println!("{key}: {} records, refused {:?}", e.records.len(), refused_records(&e, &bundle));
            }
        }
    }
    /// pile CPU test (needs D2R_GAME_FILES + D2R_CASCLIB): the RogueBonfire torso pose and mesh choice.
    /// * every clip (neutral / operating / opened) holds the same constant bone transforms at t 0, 0.5 and 1,
    ///   with identity rotation, so no clip poses the logs differently: the mode only switches mesh layers;
    /// * layer 1 (`rogue_bonfirev1Shape`, the drawn mask) is the low collapsed pile (height < 1.5 units),
    ///   layer 8 (`env_wood_rogue_bonfire_operatingShape`) the tall stacked "#" (height > 3 units).
    #[test]
    #[ignore]
    fn bonfire_torso_pose_and_layers() {
        use d2r_assets::gr2::Reader;
        let g = d2r_assets::gamefiles::require();
        let anim = g.read("data/hd/objects/env_wood/rogue_bonfire/animation/combined.animations").unwrap();
        let mut first: Option<Vec<(String, [f32; 3], [f32; 4])>> = None;
        for clip in ["rogue_bonfire_neutral", "rogue_bonfire_operating", "rogue_bonfire_opened"] {
            let a = d2r_animation::decode::read_animation(&mut Reader::new(&anim).unwrap(), clip).unwrap();
            let mut pose = Vec::new();
            for t in &a.tracks {
                let at = |time: f32| (d2r_animation::sample_original(&t.position, time).unwrap(), d2r_animation::sample_original(&t.orientation, time).unwrap());
                let (p0, q0) = at(0.);
                for time in [a.duration * 0.5, a.duration] {
                    let (p, q) = at(time);
                    assert!((0..3).all(|i| (p[i] - p0[i]).abs() < 1e-6) && (0..4).all(|i| (q[i] - q0[i]).abs() < 1e-6), "{clip} {} moves", t.name);
                }
                assert!(q0[0].abs() < 1e-6 && q0[1].abs() < 1e-6 && q0[2].abs() < 1e-6, "{clip} {} rotates: {q0:?}", t.name);
                pose.push((t.name.clone(), [p0[0], p0[1], p0[2]], [q0[0], q0[1], q0[2], q0[3]]));
            }
            println!("{clip}: {pose:?}");
            match &first {
                None => first = Some(pose),
                Some(f) => assert_eq!(f, &pose, "{clip} differs from the neutral clip"),
            }
        }
        let bytes = g.read("data/hd/objects/env_wood/rogue_bonfire/model/torso_lod0.model").unwrap();
        let model = d2r_assets::model::read_model(&mut Reader::new(&bytes).unwrap()).unwrap();
        let height = |layer: u32| {
            let m = model.meshes.iter().find(|m| m.render_layer == layer).unwrap();
            let ys = m.vertices.iter().map(|v| v.position[1]);
            let (lo, hi) = ys.fold((f32::MAX, f32::MIN), |(l, h), y| (l.min(y), h.max(y)));
            println!("layer {layer} {}: height {:.3}", m.name, hi - lo);
            hi - lo
        };
        assert!(height(1) < 1.5 && height(8) > 3.0);
        assert_eq!(MODE_MESH_MODELS[0].1, 1);
    }
    /// placed CPU pack test (needs D2R_GAME_FILES + D2R_CASCLIB): prepares the entry and prints, per
    /// placed program, the packed record count or the packaging refusal, and the records the renderer
    /// would refuse. A refused program is WITHHELD at load with that reason; the test only fails when the
    /// entry itself cannot be prepared.
    #[test]
    #[ignore = "tool: packs the prepared cache entry (D2R_PREPARED) from the installed game files"]
    fn placed_programs_pack() {
        d2r_assets::gamefiles::require();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cache = prepared::Cache::from_env().unwrap().expect("D2R_PREPARED on");
        let entry = cache.ensure(&CampFire(false), prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
        println!("entry {}", entry.dir.display());
        let report: Vec<Value> = serde_json::from_slice(&std::fs::read(entry.dir.join("camp-report.json")).unwrap()).unwrap();
        for r in &report {
            let key = r["key"].as_str().unwrap();
            if let Some(why) = r["refused"].as_str() {
                println!("{key}: REFUSED by pack: {why}");
                continue;
            }
            let bundle = entry.dir.join("bundles").join(format!("fx-{key}"));
            match ParticleEffect::load(key, &bundle, &entry.dir) {
                Ok(e) => println!("{key}: {} records packed, renderer refuses {:?}", e.records.len(), refused_records(&e, &bundle)),
                Err(e) => println!("{key}: bundle load error {e}"),
            }
        }
        for k in PLACED {
            assert!(report.iter().any(|r| r["key"] == k), "{k} missing from the report");
        }
    }
    // Pin the camp layout independently of the shared audit, which also handles packages with a prefix before the tag.
    fn camp_params_match(params: &[u8], frame_on: bool, rev: &str, fastlit: bool) -> bool {
        let frame = if frame_on { "" } else { " shapeframe-off" };
        let lit = if fastlit { "fastlit" } else { "" };
        params.strip_prefix(frame.as_bytes()).and_then(|rest| rest.strip_prefix(rev.as_bytes())) == Some(lit.as_bytes())
    }

    #[test]
    fn shape_frame_camp_fire_key() {
        let rev = packaging::pack_rev_tag();
        let frame_on = d2r_particles::pvm::bind::shape_frame_on();
        for (lit, kind, version) in [(false, "camp-fire", 18), (true, "camp-fire-lit", 19)] {
            let p = CampFire(lit);
            assert_eq!(p.kind(), kind);
            assert_eq!(p.version(), version);
            assert!(camp_params_match(&p.params(), frame_on, &rev, camp_fastlit()), "{kind}");
        }

        // Exercise both optional suffixes even when the process has latched its default pack switches.
        let rev = " turb-native";
        let off = b" shapeframe-off turb-nativefastlit";
        assert!(camp_params_match(off, false, rev, true));
        assert!(camp_params_match(b" shapeframe-off turb-native", false, rev, false));
        assert!(camp_params_match(b"fastlit", true, "", true));
        assert!(camp_params_match(b"", true, "", false));
        assert!(!camp_params_match(off, true, rev, true));
        assert!(!camp_params_match(off, false, "", true));
        assert!(!camp_params_match(off, false, rev, false));
        assert!(!camp_params_match(b" turb-nativefastlit shapeframe-off", false, rev, true));
        assert!(!camp_params_match(b" shapeframe-offfastlit turb-native", false, rev, true));
    }

    /// shape_frame: the camp fires (bonfire, waypoint fire, tiki torch, pond flies) bake Shape samples. A v10 entry
    /// is never reused, the Y-up frame converts once and reuses its entry, the off switch keeps its own entry.
    #[test]
    #[ignore = "installed game files (D2R_GAME_FILES): prepares the package under both Shape frames in a scratch cache; run alone with --test-threads=1"]
    fn shape_frame_camp_fire_identity() {
        use crate::prepared::shape_frame;
        let source = shape_frame::installed();
        // v10 used Preparer's empty params. The pack revision and FastLit tokens came later.
        let audit = shape_frame::audit_with_former_params(
            &CampFire(false), Some(10), Some(&[]), &*source, &shape_frame::scratch("camp"),
        ).unwrap();
        let rev = packaging::pack_rev_tag();
        assert!(camp_params_match(&audit.on_params, true, &rev, camp_fastlit()), "unexpected default camp parameters");
        assert!(camp_params_match(&audit.off_params, false, &rev, camp_fastlit()), "unexpected off-frame camp parameters");
        assert!(audit.frame_dependent(), "camp fires: no frame-dependent bytes");
    }
    #[test]
    fn capsule_layers_packed_for_the_object_fires() {
        assert!(specs(false).iter().chain(&specs(true)).all(|s| !s.withhold_capsule_quads), "capsule: no camp program withholds its capsules");
        assert!(pack_options().axial_quads, "capsules pack under axial_quads");
        assert!(CAPSULE_PROGRAMS.iter().all(|k| specs(false).iter().any(|s| s.key == *k)));
        assert_eq!(CampFire(false).version(), 18); // drharro Batch 18 generation (history in `version`)
        assert_eq!((CampFire(true).version(), CampFire(true).kind()), (19, ENTRY_LIT.to_string()));
        assert!(specs(true).iter().all(|s| s.lit) && specs(false).iter().all(|s| !s.lit));
        assert!(specs(false).iter().all(|s| s.soft_ps), "soft PS follows the definition for every program");
    }
    #[test]
    fn object_state_per_program_from_the_definition_paths() {
        assert_eq!(program_key("objects/env_wood/rogue_bonfire/rogue_bonfire.particles"), Some("1137bonfire"));
        assert_eq!(program_key("objects/waypoint_portals/Waypoint_Fire/vfx_waypoint_Fire.particles"), Some("1137wpfire"));
        assert_eq!(program_key("objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles"), Some("1137torch"));
        let states: BTreeMap<_, _> = specs(false).into_iter().filter_map(|s| {
            s.sim.object_state.map(|state| (s.key, state))
        }).collect();
        // Every listed state reaches its program; object programs without a row (the drharro batches) take the
        // `object_state` default 0.
        for (key, state, _) in OBJECT_STATE {
            assert_eq!(states.get(key), Some(&state), "{key}");
        }
        assert!(states.iter().all(|(k, s)| OBJECT_STATE.iter().any(|(key, _, _)| key == k) || *s == 0), "{states:?}");
    }
    #[test]
    fn objects_json_keys_keep_file_order() {
        let t = "{\n  \"null\":   { \"asset_path\": \"dummy\" },\n  \"casket_5\":   { \"asset_path\": \"caskets\" },\n}";
        assert_eq!(object_keys(t), vec![("null".into(), "dummy".into()), ("casket_5".into(), "caskets".into())]);
    }
    #[test]
    fn rotation_override_turns_offsets_45_degrees_about_y() {
        let q = OWNER_Q.map(|v| v as f64);
        let r = rotate(q, [1., 0., 0.]);
        assert!((r[0] - 0.70710678).abs() < 1e-6 && r[1].abs() < 1e-9 && (r[2] + 0.70710678).abs() < 1e-6, "{r:?}");
    }
    /// CPU probe (needs D2R_GAME_FILES): light renderers of the camp programs (inputs + props).
    /// Prepares the entry (CPU) and checks the renderer's soft rule: every non-ribbon record whose
    /// renderer declares SoftParticles carries `source-soft11.d12` with the definition's distance.
    #[test]
    #[ignore = "tool: packs the prepared cache entry (D2R_PREPARED) from the installed game files"]
    fn soft_records_carry_the_source_distance() {
        d2r_assets::gamefiles::require();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cache = prepared::Cache::from_env().unwrap().expect("D2R_PREPARED on");
        let entry = cache.ensure(&CampFire(false), prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
        let dir = entry.dir.clone();
        println!("entry {}", dir.display());
        let mut soft = 0;
        for (src, key, _) in PROGRAMS {
            let bundle = dir.join("bundles").join(format!("fx-{key}"));
            let Ok(e) = ParticleEffect::load(key, &bundle, &dir) else { continue };
            let b = d2r_assets::gamefiles::read_under(Path::new("C:/none"), src).unwrap();
            let program = d2r_particles::pvm::EffectProgram::bind(&b).unwrap();
            let meta: Value = serde_json::from_slice(&std::fs::read(bundle.join("effect.json")).unwrap()).unwrap();
            let metas = meta["records"].as_array().unwrap();
            assert_eq!(metas.len(), e.records.len());
            for (m, r) in metas.iter().zip(&e.records) {
                let props = crate::map_particles::native_particles::renderer_properties(&program, m["layer"].as_u64().unwrap() as usize, m["renderer"].as_u64().unwrap()).unwrap();
                if m["ribbon"] == true || props.get("SoftParticles").copied().unwrap_or(0) == 0 {
                    continue;
                }
                let want = f32::from_bits(props["SoftParticles.SoftnessDistance"]);
                assert_eq!(r.soft_distance(), Some(want), "{key} record {}/{}", m["layer"], m["renderer"]);
                soft += 1;
            }
        }
        println!("{soft} soft records carry the source distance");
        assert!(soft > 0);
    }
    /// Waypoint glow records 0-2: per-particle UV scale/offset the original VS reads from the raw stream
    /// (cb4[9] = elements 5, 6, 7, 8: base, blend, BlendMask, AlphaMask = sample bytes 128..192),
    /// and the VS colour/alpha words, at several recorded frames. D2R_CAMP_ENTRY = the prepared entry.
    #[test]
    #[ignore]
    fn probe_waypoint_glow_uv() {
        let Ok(dir) = std::env::var("D2R_CAMP_ENTRY") else { return };
        let dir = std::path::PathBuf::from(dir);
        let bundle = dir.join("bundles").join("fx-1137wpfire");
        let e = ParticleEffect::load("1137wpfire", &bundle, &dir).unwrap();
        let fl = |s: &[u8], o: usize| (0..4).map(|i| f32::from_le_bytes(s[o + i * 4..o + i * 4 + 4].try_into().unwrap())).collect::<Vec<_>>();
        for ri in 0..3 {
            let g = &e.geometry[ri].0;
            let ix: Vec<u32> = e.geometry[ri].1.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            println!("== record {ri} geometry: {} vertices, indices {ix:?}, textures {:?}", g.len() / 76, e.textures[ri].iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>());
            for v in g.chunks_exact(76) {
                println!("  pos {:?} uv {:?} uv2 {:?}", &fl(v, 0)[..3], &fl(v, 44)[..2], &fl(v, 52)[..2]);
            }
        }
        let id: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 10., 1.];
        for ri in 0..3 {
            let (cb, st) = crate::map_particles::export_particles(&e.records[ri], 398, &id, &id, &id).unwrap();
            let u = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            println!("== record {ri} f398 cb4[0..3] {:?} cb4[9] {:?} cb4[13] {:?} cb4[16..18] {:?}", (320..348).map(|i| u(&cb[..], i)).collect::<Vec<_>>(), (164..168).map(|i| u(&cb[..], i)).collect::<Vec<_>>(), (180..184).map(|i| u(&cb[..], i)).collect::<Vec<_>>(), (192..200).map(|i| u(&cb[..], i)).collect::<Vec<_>>());
            println!("  stream words 0..64 {:?}", (0..64).map(|i| f32::from_bits(u(&st[..], i))).collect::<Vec<_>>());
        }
        for ri in 0..3 {
            let r = &e.records[ri];
            let on: Vec<usize> = (0..r.store.frames()).filter(|f| r.enabled(*f)).collect();
            println!("== record {ri}: {} enabled of {} frames, first {:?} last {:?}", on.len(), r.store.frames(), on.first(), on.last());
            for f in on.iter().step_by((on.len() / 6).max(1)) {
                let fr = r.store.frame(*f).unwrap();
                let s = &fr.sample[..];
                println!("  f{f}: scale {:?} base {:?} blend {:?} bmask {:?} amask {:?} words48..128 {:?}", fl(s, 16), fl(s, 128), fl(s, 144), fl(s, 160), fl(s, 176), (48..128).step_by(16).map(|o| fl(s, o)).collect::<Vec<_>>());
            }
        }
    }
    /// Waypoint layer 8 mesh (General.Mesh of the installed program): vertex paint per part, alpha
    /// histogram, and whether the outline vertices (UV v at its extremes) carry low alpha.
    #[test]
    #[ignore]
    fn probe_waypoint_mesh_paint() {
        let gf = d2r_assets::gamefiles::require();
        for rel in ["data/hd/vfx/meshes/fx_mesh_fireballVertPaint.model", "data/hd/vfx/meshes/fx_mesh_fireballVertPaint_lod0.model"] {
            let Ok(b) = gf.read(rel) else { println!("{rel}: absent"); continue };
            for part in crate::prepared::mesh::parts(&b).unwrap() {
                let n = part.positions.len() / 3;
                let Some(c) = &part.colors else { println!("{rel} part {}: {n} vertices, no DiffuseColor0", part.name); continue };
                let mut hist = [0usize; 5];
                for px in c {
                    hist[(px[3] as usize * 5 / 256).min(4)] += 1;
                }
                let (vmin, vmax) = part.uvs.chunks_exact(2).fold((f32::MAX, f32::MIN), |(a, b), uv| (a.min(uv[1]), b.max(uv[1])));
                let edge: Vec<u8> = part.uvs.chunks_exact(2).zip(c).filter(|(uv, _)| uv[1] <= vmin + 1e-3 || uv[1] >= vmax - 1e-3).map(|(_, px)| px[3]).collect();
                println!("{rel} part {}: {n} vertices, alpha histogram (0-51,..,204-255) {hist:?}, uv.v {vmin}..{vmax}, outline alpha {:?}", part.name, edge);
            }
        }
    }
    /// The WITHHELD BillboardingMode 4 capsule layers (torch 19, waypoint 20/23, bonfire 28): every UV /
    /// flip / atlas / billboarding property with its numeric words (installed files).
    #[test]
    #[ignore]
    fn probe_capsule_layers() {
        d2r_assets::gamefiles::require();
        for (key, layers) in [("1137torch", &[19usize][..]), ("1137wpfire", &[20, 23]), ("1137bonfire", &[28])] {
            let src = PROGRAMS.iter().find(|p| p.1 == key).unwrap().0;
            let b = d2r_assets::gamefiles::read_under(Path::new("C:/none"), src).unwrap();
            let program = d2r_particles::pvm::EffectProgram::bind(&b).unwrap();
            let model = program.model();
            for &li in layers {
                let lp = &program.layers[li];
                let cache = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).unwrap();
                for rid in cache.links("Renderers") {
                    let rr = model.object(rid).unwrap();
                    let mut kv = Vec::new();
                    for u in rr.links("Properties") {
                        let Some(o) = model.object(u) else { continue };
                        let name = o.string("PropertyName");
                        if ["UV", "Flip", "Atlas", "Billboard", "Capsule", "Axis"].iter().any(|k| name.contains(k)) {
                            let w: Vec<u32> = o.bytes("PropertyValueNumeric").chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
                            kv.push(format!("{name}={:?}{w:?}", o.string("PropertyValueStr")));
                        }
                    }
                    println!("{key} layer {li} rid {rid}: {}", kv.join(" | "));
                }
            }
        }
    }
    /// Waypoint glow layers 4/5/7: every mask/UV/blend property with all numeric words (installed file).
    #[test]
    #[ignore]
    fn probe_waypoint_glow_material() {
        d2r_assets::gamefiles::require();
        let src = PROGRAMS.iter().find(|p| p.1 == "1137wpfire").unwrap().0;
        let b = d2r_assets::gamefiles::read_under(Path::new("C:/none"), src).unwrap();
        let program = d2r_particles::pvm::EffectProgram::bind(&b).unwrap();
        let model = program.model();
        for li in [4usize, 5, 7] {
            let lp = &program.layers[li];
            let cache = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).unwrap();
            let rid = cache.links("Renderers")[0];
            let rr = model.object(rid).unwrap();
            println!("== layer {li}");
            for u in rr.links("Properties") {
                let Some(o) = model.object(u) else { continue };
                let name = o.string("PropertyName");
                let num = o.bytes("PropertyValueNumeric");
                let words: Vec<String> = num.chunks_exact(4).map(|c| { let w = u32::from_le_bytes(c.try_into().unwrap()); format!("{w:#x}/{}", f32::from_bits(w)) }).collect();
                println!("  {name} = {:?} {:?}", o.string("PropertyValueStr"), words);
            }
        }
    }
    #[test]
    #[ignore]
    fn probe_layer_textures() {
        // Per renderer of each fire program: class, billboarding mode, mesh, textures, blend (installed files).
        d2r_assets::gamefiles::require();
        // D2R_PROBE_KEYS=key1,key2 probes those programs instead of the first four.
        let keys = std::env::var("D2R_PROBE_KEYS").unwrap_or_default();
        let pick: Vec<_> = if keys.is_empty() { PROGRAMS.iter().take(4).collect() } else { PROGRAMS.iter().filter(|p| keys.split(',').any(|k| k == p.1)).collect() };
        for (src, _, _) in pick {
            let b = d2r_assets::gamefiles::read_under(Path::new("C:/none"), src).unwrap();
            let program = d2r_particles::pvm::EffectProgram::bind(&b).unwrap();
            let model = program.model();
            println!("== {src}");
            for (li, lp) in program.layers.iter().enumerate() {
                let Some(cache) = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)) else { continue };
                for (ri, rid) in cache.links("Renderers").into_iter().enumerate() {
                    let Some(rr) = model.object(rid) else { continue };
                    let mut kv = Vec::new();
                    for u in rr.links("Properties") {
                        let Some(o) = model.object(u) else { continue };
                        let name = o.string("PropertyName");
                        let st = o.string("PropertyValueStr");
                        let num = o.bytes("PropertyValueNumeric");
                        let w0 = num.get(..4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).unwrap_or(0);
                        if !st.is_empty() {
                            kv.push(format!("{name}={st}"));
                        } else if ["General.BillboardingMode", "Transparent", "Transparent.Type", "Distortion", "GeometryBillboard", "GeometryMesh", "GeometryLight", "GeometryDecal", "GeometryRibbon", "Atlas"].contains(&name) {
                            kv.push(format!("{name}={w0}"));
                        }
                    }
                    println!("layer {li} r{ri} rid {rid} class {} | {}", lp.renderers.get(ri).map_or(-1, |r| r.class), kv.join(" | "));
                }
            }
        }
    }
    #[test]
    #[ignore]
    fn probe_light_renderers() {
        d2r_assets::gamefiles::require();
        for (src, _, _) in PROGRAMS {
            let b = d2r_assets::gamefiles::read_under(Path::new("C:/none"), src).unwrap();
            let program = d2r_particles::pvm::EffectProgram::bind(&b).unwrap();
            println!("== {src} unresolved {:?}", program.unresolved_functions);
            for (li, lp) in program.layers.iter().enumerate() {
                for (ri, r) in lp.renderers.iter().enumerate() {
                    let props = crate::map_particles::native_particles::renderer_properties(&program, li, ri as u64).unwrap();
                    if let Some(m) = props.get("General.BillboardingMode") {
                        println!("layer {li} renderer {ri} class {} General.BillboardingMode {m}", r.class);
                    }
                    if props.get("GeometryLight").copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    println!("layer {li} renderer {ri} class {} inputs {:?}", r.class, r.inputs.iter().map(|i| (i.semantic, i.name.as_str())).collect::<Vec<_>>());
                    println!("  props {:?}", props.iter().filter(|(k, _)| k.contains("ight") || k.contains("tten")).map(|(k, v)| (k.as_str(), *v, f32::from_bits(*v))).collect::<Vec<_>>());
                }
            }
        }
    }

    /// Pre-pack `camp-fire-lit` v15 on CPU and assert all 4 Act V Harrogath fire
    /// programs (`1137etowntorch`, `1137tikitorch2`, `1137bbq`, `1137chan`) pack cleanly with records > 0.
    #[test]
    #[ignore]
    fn prepare_harrogath_fires() {
        d2r_assets::gamefiles::require();
        let cache = prepared::Cache::from_env().unwrap().expect("D2R_PREPARED on");
        let entry = cache.ensure(&CampFire(true), prepared::source_or(vec![]).as_ref()).expect("ensure CampFire(true)");
        for key in ["1137etowntorch", "1137tikitorch2", "1137bbq", "1137chan"] {
            let dir = entry.dir.join("bundles").join(format!("fx-{key}"));
            let eff = crate::map_particles::pack::read_file(&dir.join("effect.json")).unwrap_or_else(|e| panic!("{key}: {e}"));
            let v: Value = serde_json::from_slice(&eff).unwrap();
            let recs = v["records"].as_array().map_or(0, Vec::len);
            let refused = v["refused"].as_array().map_or(0, Vec::len);
            println!("harrogath fire {key}: records={recs} refused={refused}");
            assert!(recs > 0, "{key}: expected > 0 packed particle records");
        }
    }

    #[test]
    fn camp_models_relift_when_late_collision_floor_arrives() {
        use crate::map_viewer::{FloorMap, HeightField};
        use std::sync::Arc;

        let flat = |y: f32| {
            Arc::new(
                HeightField::from_triangles(vec![
                    [[5700., y, 350.], [5950., y, 350.], [5700., y, 600.]],
                    [[5950., y, 350.], [5950., y, 600.], [5700., y, 600.]],
                ])
                .unwrap(),
            )
        };
        let mut floor = FloorMap::default();
        floor.fields.insert("terrain:0_0".into(), flat(-0.05378989));

        let mut world = [0.0f32; 16];
        world[0] = 1.0;
        world[5] = 1.0;
        world[10] = 1.0;
        world[15] = 1.0;
        world[12] = 5826.0;
        world[13] = 0.0;
        world[14] = 456.0;

        let mut worlds = vec![(0usize, world)];
        let mut base = vec![(0usize, world)];
        let owners = vec![0usize];
        let mut roots = BTreeMap::from([(0usize, world)]);
        let grounds = vec![[5826.0f32, 456.0]];
        let mut lifted = vec![None];
        let mut owner_lifted = BTreeMap::new();
        let mut snap: Option<FloorSnap> = None;

        // First lift samples the base terrain (-0.0538).
        assert!(!floor_snap_matches(&snap, &floor));
        snap = Some(capture_floor_snap(&floor));
        let (moved, _) = apply_model_floor_lift(
            &mut worlds, &mut base, &owners, &mut roots, &grounds, &mut lifted, &mut owner_lifted,
            &|x, z| floor.unit_height(x, z), true,
        );
        assert_eq!(moved, 1);
        assert!((worlds[0].1[13] - (-0.05378989)).abs() < 1e-4);
        assert!((roots[&0][13] - (-0.05378989)).abs() < 1e-4);
        // Unchanged floor fields match snapshot.
        assert!(floor_snap_matches(&snap, &floor));

        // Admitting the Harrogath waypoint collision floor invalidates snapshot and re-lifts
        // the preset model and root cleanly to Y = 1.1646 without double-counting the prior lift.
        floor.fields.insert("physics:harrogath-waypoint".into(), flat(1.1646191));
        assert!(!floor_snap_matches(&snap, &floor));
        snap = Some(capture_floor_snap(&floor));
        let (moved, _) = apply_model_floor_lift(
            &mut worlds, &mut base, &owners, &mut roots, &grounds, &mut lifted, &mut owner_lifted,
            &|x, z| floor.unit_height(x, z), true,
        );
        assert_eq!(moved, 1);
        assert!((worlds[0].1[13] - 1.1646191).abs() < 1e-4, "world y={}", worlds[0].1[13]);
        assert!((base[0].1[13] - 1.1646191).abs() < 1e-4, "base y={}", base[0].1[13]);
        assert!((roots[&0][13] - 1.1646191).abs() < 1e-4, "root y={}", roots[&0][13]);
        assert!(floor_snap_matches(&snap, &floor));
    }

    #[test]
    fn hellgate_lazy_dynamic_state_transition_emits_portal_particles() {
        use crate::map_particles as mp;
        use std::sync::Arc;
        let root = std::path::PathBuf::from(".");
        d2r_assets::gamefiles::require();
        let source = "data/hd/vfx/particles/objects/dummy/hell_gate/FX_Hellgate.particles";
        let effect = match crate::world_host::object_fx::bind_one_direct(&root, source, true) {
            Some(Ok(e)) => e,
            Some(Err(e)) => panic!("bind_one_direct FX_Hellgate failed: {e}"),
            None => panic!("FX_Hellgate not in object_fx PROGRAMS"),
        };
        assert!(!effect.records.is_empty(), "FX_Hellgate must have template records");
        let empty = Arc::new(mp::Catalogue { effects: BTreeMap::new() });
        let mut streamer = mp::ParticleStreamer::new(empty, BTreeMap::new()).unwrap();
        streamer
            .attach_native(mp::native_particles::NativeConfig::new(&root))
            .unwrap();
        // Lazily insert into catalogue AFTER attach_native (mirrors ensure_lazy_program / late_fx).
        let key = source.to_ascii_lowercase();
        let mut effects = BTreeMap::new();
        effects.insert(key.clone(), effect);
        streamer.catalogue = Arc::new(mp::Catalogue { effects });
        let placement = VfxPlacement {
            window: (16, 0),
            entity: "hell_gate/entity_root".into(),
            id: 0x4000_0000_0000_0000 | 116,
            source: "data/hd/objects/dummy/hell_gate.json".into(),
            filename: source.into(),
            hard_kill_on_destroy: false,
            world: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [204., 0., 138., 1.]],
        };
        let owner = ParticleOwner { q: [0., 0., 0., 1.], state: 0 };
        let serial = streamer.spawn_dynamic(&placement, owner, 0.0).unwrap();
        let native = streamer.native.as_ref().unwrap();
        assert!(native.sims.contains_key(&serial), "lazy dynamic effect must start a NativeSim");
        assert!(native.report().errors.is_empty(), "native errors: {:?}", native.report().errors);

        let alive_total = |s: &mp::ParticleStreamer| -> usize {
            let inst = &s.native.as_ref().unwrap().sims[&serial].inst;
            (0..inst.layer_count()).map(|l| inst.alive(l)).sum()
        };
        // Advance at state 0 (closed), then transition 0 -> 1 -> 2.
        streamer.advance_placements(1.0);
        let alive_0 = alive_total(&streamer);
        streamer.set_dynamic_state(serial, 1);
        streamer.advance_placements(2.5);
        let alive_1 = alive_total(&streamer);
        streamer.set_dynamic_state(serial, 2);
        streamer.advance_placements(4.5);
        let alive_2 = alive_total(&streamer);
        let errs = streamer.native.as_ref().unwrap().report().errors;
        println!("FX_Hellgate alive particles: state0={alive_0}, state1={alive_1}, state2={alive_2}, errors={errs:?}");
        assert!(errs.is_empty(), "FX_Hellgate tick errors: {errs:?}");
        assert!(alive_2 > 0, "FX_Hellgate must emit live portal particles in state 2 (got state0={alive_0}, state1={alive_1}, state2={alive_2})");
    }
}
