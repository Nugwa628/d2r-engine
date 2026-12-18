//! The HD particle effects of server-spawned objects (initially the town portal).
//!
//! # Source chain
//!
//! - The server sends the object (0x51: objects.txt record, position, mode). d2r-client maps the record to its HD
//!   definition (`data/hd/objects/objects.json` key -> `data/hd/objects/<asset_path>/<key>.json`) and supplies it to
//!   the world host (`ServerObjectHost::object_command`, client HOOK -> [`supply`]).
//! - Every entity of the definition with a `VfxDefinitionComponent` is one effect placement: the camp rule
//!   (`camp_fx::CampFx::from_plan`): the entity's authored position rotated by the root `rotationOverride`
//!   and added to the object's ground position; owner rotation = `rotationOverride`.
//! - Programs: an effect plays only when its program is in the particle catalogue: the camp programs
//!   (`camp_fx::PROGRAMS`, for example a server torch) and [`PROGRAMS`], packed into the prepared entry
//!   `objfx[-lit]` with the camp object settings (native seed root word 0, slot added, owner rotation, object state).
//! - `town_portal.json`: entity_root carries `VfxDefinitionComponent`
//!   `data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_NewStuff.particles` (hardKillOnDestroy
//!   false). Its head and torso models are not installed, so the effect is the whole visible portal.
//! - `__a_ObjectState` = the object's live mode (0x51 mode, 0x0E, and the client's own operate step, d2r-client
//!   `portal_pick`, via [`set_mode`]). Mapping the classic mode to the HD state one to one is a HYPOTHESIS
//!   (the camp programs use the same rule: objmode.txt Neutral 0 / Operating 1 / Opened 2).
//! - Town portals use the base program (vfx_0) unless the current world confirms Chronicle for this
//!   object and its program (vfx_1) is loaded. Red portals have separate definitions and programs.
//!
//! # Not here
//!
//! - Objects the regular camp path draws (bound to a plan preset, `PresetBinding::bound`) keep their camp
//!   placements; they are skipped.
//! - World height: the floor height at the object (`ServerObjects` uses the same ground); the camp path uses
//!   y = 0. HYPOTHESIS.
//!
//! `D2R_OBJECT_FX=0`: no catalogue entry and no placements.
use crate::map_particles::{Catalogue, ParticleEffect, ParticleOwner, ParticleStreamer};
use crate::prepared::packaging;
use d2r_assets::prepared::{self, Inputs, Outputs, Preparer};
use d2r_map::map_vfx::{VfxPlacement, WindowKey};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
pub use super::object_state::*;

const TOWN_PORTAL: &str = "data/hd/objects/vfx_only/town_portal.json";
const BASE_PORTAL_FX: &str = "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles";
const CHRONICLE_PORTAL_FX: &str = "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_chronicle.particles";
const HORADRIC_STAFF_FX: &str = "data/hd/vfx/particles/missiles/horadric_staff/fx_horadric_staff.particles";
const DURIEL_PORTAL_DUST_FX: &str = "data/hd/vfx/particles/objects/destructibles/duriel_portal/fx_durielportaldust.particles";

fn is_horadric_staff_fx(source: &str) -> bool {
    source.replace('\\', "/").eq_ignore_ascii_case(HORADRIC_STAFF_FX)
}

fn is_duriel_portal_dust_fx(source: &str) -> bool {
    source.replace('\\', "/").eq_ignore_ascii_case(DURIEL_PORTAL_DUST_FX)
}

/// (installed program, bundle key, pack object state): object programs outside the camp set. The pack records
/// at the given `__a_ObjectState` (the live simulation takes the object's mode): the town portal at Opened (2);
/// the Den shrine at Operating (1), the only state whose layers live (round 1315 CPU probe: states 0 and 2 keep
/// only the root layers alive).
///
/// every other program of an installed shrine definition (`probe_shrine_programs`, 90
/// definitions under `shrines*`). A pack covers one state: the per-layer capacities come from that state's live
/// particles, so a layer that lives only in another state draws nothing there. HOST POLICY: each program packs at
/// the state with the most live layers besides Root over 600 frames (ties: the lower state). Health and mana
/// shrines: Operating (1), whose live layers include every Neutral layer (the liquid mesh); most magic shrines:
/// Neutral (0), the burning look before use (their Operating burst is then not drawn). The table is in the wiki
/// (Connected client portals and objects, round 1319c).
///
/// the red portal programs (objects.txt records 60, 321, 377, 565, 566; their own definitions, not a
/// variant), packed at Opened (2) like the town portal. `holy_shrine_act_1` packs at Operating (1): under the
/// round 1319h host its layers live only there (`probe_host_programs`; round 1319c could not simulate it). Their keys (`*portal_h`) do not start with `1319`,
/// so `D2R_SHRINE_FX=0` keeps them; `D2R_RED_PORTAL_FX=0` leaves them out.
pub const PROGRAMS: [(&str, &str, i32); 162] = [
    (BASE_PORTAL_FX, "1314townportal", 2),
    (CHRONICLE_PORTAL_FX, "chronicleportal", 2),
    ("data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff_newred.particles", "redportal_h", 2),
    ("data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff_redversion.particles", "redversionportal_h", 2),
    (
        "data/hd/vfx/particles/objects/shrines_other/magic_shrines_caves_act_1/vfx_act1_magic_shrines_caves_act_1.particles",
        "1314shrinecave1",
        1,
    ),
    ("data/hd/vfx/particles/env/expansion/wildtemple/fx_act5wildtemple_haze_20x20.particles", "1319fxact5wildtemplehaze20x2", 0),
    ("data/hd/vfx/particles/objects/shrines_healthmana/act_1_jail_health_shrine/vfx_act_1_jail_health_shrine.particles", "1319act1jailhealthshrine", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/act_1_jail_mana_shrine/vfx_act_1_jail_mana_shrine.particles", "1319act1jailmanashrine", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/blood_fountain/blood_fountain_vfx.particles", "1319bloodfountainvfx", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/bull_shrine/vfx_bull_shrine.particles", "1319bullshrine", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/health_shrine_caves_act_1/vfx_health_shrine_caves_act_1.particles", "1319healthshrinecavesact1", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/inner_hell_health_shrine_1/vfx_inner_hell_health_shrine_1.particles", "1319innerhellhealthshrine1", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/inner_hell_mana_shrine_1/vfx_inner_hell_mana_shrine_1.particles", "1319innerhellmanashrine1", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/maggot_shrine_health/vfx_maggot_shrine_health.particles", "1319maggotshrinehealth", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/maggot_shrine_mana/vfx_maggot_shrine_mana.particles", "1319maggotshrinemana", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/mana_shrine_caves_act_1/vfx_mana_shrine_caves_act_1.particles", "1319manashrinecavesact1", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/mephisto_shrine_4/vfx_mephisto_shrine_4.particles", "1319mephistoshrine4", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/mephisto_shrine_5/vfx_mephisto_shrine_5.particles", "1319mephistoshrine5", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/palace_shrine/vfx_palace_shrine.particles", "1319palaceshrine", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_altar/vfx_shrine_altar.particles", "1319shrinealtar", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_arcane_health/vfx_shrine_arcane_health.particles", "1319shrinearcanehealth", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_arcane_mana/vfx_shrine_arcane_mana.particles", "1319shrinearcanemana", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_baal_1/vfx_shrine_baal_1.particles", "1319shrinebaal1", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_baal_2/vfx_shrine_baal_2.particles", "1319shrinebaal2", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_baal_health/vfx_shrine_baal_health.particles", "1319shrinebaalhealth", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_baal_mana/vfx_shrine_baal_mana.particles", "1319shrinebaalmana", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health/vfx_shrine_health.particles", "1319shrinehealth", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_dungeon/vfx_shrine_health_dungeon.particles", "1319shrinehealthdungeon", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_exp/vfx_shrine_health_exp.particles", "1319shrinehealthexp", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_ice_cave/vfx_shrine_health_ice_cave.particles", "1319shrinehealthicecave", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_kurast/vfx_shrine_health_kurast.particles", "1319shrinehealthkurast", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_health_sewer/vfx_shrine_health_sewer.particles", "1319shrinehealthsewer", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana/vfx_shrine_mana.particles", "1319shrinemana", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_dungeon/vfx_shrine_mana_dungeon.particles", "1319shrinemanadungeon", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_exp/vfx_shrine_mana_exp.particles", "1319shrinemanaexp", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_ice_cave/vfx_shrine_mana_ice_cave.particles", "1319shrinemanaicecave", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_kurast/vfx_shrine_mana_kurast.particles", "1319shrinemanakurast", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_mana_sewer/vfx_shrine_mana_sewer.particles", "1319shrinemanasewer", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_temple_health/vfx_shrine_temple_health.particles", "1319shrinetemplehealth", 1),
    ("data/hd/vfx/particles/objects/shrines_healthmana/shrine_temple_mana/vfx_shrine_temple_mana.particles", "1319shrinetemplemana", 1),
    ("data/hd/vfx/particles/objects/shrines_other/act_1_cathedral_shrine/vfx_act1_cathedral_shrine.particles", "1319act1cathedralshrine", 0),
    ("data/hd/vfx/particles/objects/shrines_other/act_1_jail_shrine/vfx_act_1_jail_shrine.particles", "1319act1jailshrine", 0),
    ("data/hd/vfx/particles/objects/shrines_other/deer_shrine/vfx_deer_shrine.particles", "1319deershrine", 1),
    ("data/hd/vfx/particles/objects/shrines_other/desert_shrine_00/vfx_desert_shrine_00.particles", "1319desertshrine00", 1),
    ("data/hd/vfx/particles/objects/shrines_other/desert_shrine_01/vfx_desert_shrine_01.particles", "1319desertshrine01", 1),
    ("data/hd/vfx/particles/objects/shrines_other/desert_shrine_03/vfx_desert_shrine_03.particles", "1319desertshrine03", 0),
    ("data/hd/vfx/particles/objects/shrines_other/desert_shrine_04/vfx_desert_shrine_04.particles", "1319desertshrine04", 1),
    ("data/hd/vfx/particles/objects/shrines_other/dungeon_shrine_magic/vfx_dungeon_shrine_magic.particles", "1319dungeonshrinemagic", 0),
    ("data/hd/vfx/particles/objects/shrines_other/harem_shrine_1/harem_shrine_1.particles", "1319haremshrine1", 0),
    ("data/hd/vfx/particles/objects/shrines_other/harem_shrine_2/harem_shrine_2.particles", "1319haremshrine2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/hell_shrine_1/vfx_hell_shrine_1.particles", "1319hellshrine1", 1),
    ("data/hd/vfx/particles/objects/shrines_other/holy_shrine_act_1/vfx_holy_shrine_act_1.particles", "1319holyshrineact1", 1),
    ("data/hd/vfx/particles/objects/shrines_other/inner_hell_magic_shrine_1/vfx_inner_hell_magic_shrine_1.particles", "1319innerhellmagicshrine1", 1),
    ("data/hd/vfx/particles/objects/shrines_other/inner_hell_magic_shrine_2/vfx_inner_hell_magic_shrine_2.particles", "1319innerhellmagicshrine2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/inner_hell_magic_shrine_3/vfx_inner_hell_magic_shrine_3.particles", "1319innerhellmagicshrine3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/jungle_shrine_2/vfx_jungle_shrine_2.particles", "1319jungleshrine2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/jungle_shrine_3/vfx_jungle_shrine_3.particles", "1319jungleshrine3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/jungle_shrine_4/vfx_jungle_shrine_4.particles", "1319jungleshrine4", 0),
    ("data/hd/vfx/particles/objects/shrines_other/jungle_shrine_5/vfx_jungle_shrine_5.particles", "1319jungleshrine5", 0),
    ("data/hd/vfx/particles/objects/shrines_other/mephisto_shrine_1/vfx_mephisto_shrine_1.particles", "1319mephistoshrine1", 0),
    ("data/hd/vfx/particles/objects/shrines_other/mephisto_shrine_2/vfx_mephisto_shrine_2.particles", "1319mephistoshrine2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/mephisto_shrine_3/vfx_mephisto_shrine_3.particles", "1319mephistoshrine3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/outer_shrine_hell_2/vfx_outer_shrine_hell_2.particles", "1319outershrinehell2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/outer_shrine_hell_3/vfx_outer_shrine_hell_3.particles", "1319outershrinehell3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_baal_magic/vfx_shrine_baal_magic.particles", "1319shrinebaalmagic", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_baal_magic_3/vfx_shrine_baal_magic_3.particles", "1319shrinebaalmagic3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_ball_magic_2/vfx_shrine_ball_magic_2.particles", "1319shrineballmagic2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_arcane_sanctuary_1/vfx_shrine_magic_arcane_sanctuary_1.particles", "1319shrinemagicarcanesanctua", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_arcane_sanctuary_2/vfx_act1_shrine_magic_arcane_sanctuary_2.particles", "1319act1shrinemagicarcanesan", 1),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_ice_cave/vfx_shrine_magic_ice_cave.particles", "1319shrinemagicicecave", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_ice_cave_2/vfx_magic_ice_cave_2.particles", "1319magicicecave2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_sewer/vfx_shrine_magic_sewer.particles", "1319shrinemagicsewer", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_sewer_2/vfx_shrine_magic_sewer_2.particles", "1319shrinemagicsewer2", 1),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_sewer_3/vfx_magic_sewer_3.particles", "1319magicsewer3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_snow_1/vfx_shrine_magic_snow_1.particles", "1319shrinemagicsnow1", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_magic_snow_2/vfx_shrine_magic_snow_2.particles", "1319shrinemagicsnow2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_temple_magic_1/vfx_shrine_temple_magic_1.particles", "1319shrinetemplemagic1", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_temple_magic_2/vfx_shrine_temple_magic_2.particles", "1319shrinetemplemagic2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_temple_magic_3/vfx_shrine_temple_magic_3.particles", "1319shrinetemplemagic3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_wilderness_exp_1/vfx_shrine_wilderness_exp_1.particles", "1319shrinewildernessexp1", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_wilderness_exp_2/vfx_shrine_wilderness_exp_2.particles", "1319shrinewildernessexp2", 0),
    ("data/hd/vfx/particles/objects/shrines_other/shrine_wilderness_exp_3/vfx_shrine_wilderness_exp_3.particles", "1319shrinewildernessexp3", 0),
    ("data/hd/vfx/particles/objects/shrines_other/snake_woman_shrine/vfx_snake_woman_shrine.particles", "1319snakewomanshrine", 0),
    ("data/hd/vfx/particles/objects/shrines_other/stele_shrine/vfx_stele_shrine.particles", "1319steleshrine", 1),
    ("data/hd/vfx/particles/objects/shrines_other/tainted_sun_shrine/vfx_tainted_sun_shrine.particles", "1319taintedsunshrine", 1),
    // The shrine type overlays an unused magic shrine carries ([`SHRINE_ICONS`]), the
    // single program of each `data/hd/overlays/common/shrine_<type>.json`. Every one loops (CPU probe: the same live
    // layers at frame 600); packed at Neutral (0), the mode they show in. Base entry (keys outside `1319*`).
    ("data/hd/vfx/particles/overlays/common/shrine_armor/vfx_shrine_armor_looping.particles", "1204iconshrinearmor", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_combat/vfx_shrine_combat_looping.particles", "1204iconshrinecombat", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_resist_lightning/vfx_shrine_resist_lightning.particles", "1204iconshrineresistlightning", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_resist_fire/vfx_shrine_resist_fire.particles", "1204iconshrineresistfire", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_resist_cold/vfx_shrine_resist_cold_overlay.particles", "1204iconshrineresistcold", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_resist_poison/vfx_shrine_resist_poison_looping.particles", "1204iconshrineresistpoison", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_skill/vfx_shrine_skill_looping.particles", "1204iconshrineskill", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_mana_regen/vfx_shrine_mana_regen.particles", "1204iconshrinemanaregen", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_stamina/vfx_shrine_stamina_looping.particles", "1204iconshrinestamina", 0),
    ("data/hd/vfx/particles/overlays/common/shrine_experience/vfx_shrine_experience_looping.particles", "1204iconshrineexperience", 0),
    // Refilling Shrine reference: `forest_altar.json` (objects.txt 81) lives under
    // `env_stone/` rather than `shrines*`, so round 1319c missed it and `prepared::Particles` skipped it in
    // lit mode. Packed in the fast base entry at Operating (1) with multi-state capacity (Neutral golden light
    // layer 1 + mist, Operating red light layer 3 [1,0,0] power 3602 + operating layers, Opened dark).
    ("data/hd/vfx/particles/objects/env_stone/forest_altar/vfx_forest_altar.particles", "1204forestaltar", 1),
    // The missing spring and well effects cover all 14 `OperateFn == 22` wells and fountains across Acts I-V.
    ("data/hd/vfx/particles/objects/fountains/fountain_1/vfx_fountain_1.particles", "1204wellfountain1", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_2/vfx_fountain_2.particles", "1204wellfountain2", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_3/vfx_fountain_3.particles", "1204wellfountain3", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_4/vfx_fountain_4.particles", "1204wellfountain4", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_5/vfx_fountain_5.particles", "1204wellfountain5", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_6/vfx_fountain_6.particles", "1204wellfountain6", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_7/vfx_fountain_7.particles", "1204wellfountain7", 0),
    ("data/hd/vfx/particles/objects/fountains/fountain_8/vfx_fountain_8.particles", "1204wellfountain8", 0),
    ("data/hd/vfx/particles/objects/wells/tomb_well/vfx_tomb_well.particles", "1204welltomb", 0),
    ("data/hd/vfx/particles/objects/wells/well_exp/vfx_well_exp.particles", "1204wellexp", 0),
    ("data/hd/vfx/particles/objects/wells/well_snowy/vfx_well_snowy.particles", "1204wellsnowy", 0),
    ("data/hd/vfx/particles/objects/wells/well_baal/vfx_well_baal.particles", "1204wellbaal", 0),
    ("data/hd/vfx/particles/objects/wells/well_temple/vfx_well_temple.particles", "1204welltemple", 0),
    ("data/hd/vfx/particles/objects/wells/well_ice_cave/vfx_well_ice_cave.particles", "1204wellicecave", 0),
    // Act I HP spring (`healing_well.json`, id 84) and the
    // remaining `objects/wells/*` + `fountain.json` VFX missed by round 1319c (which only scanned `shrines*`).
    ("data/hd/vfx/particles/objects/wells/healing_well/vfx_healing_well.particles", "1204wellhealing", 1),
    ("data/hd/vfx/particles/objects/wells/mana_well_1/vfx_Mana_Well_1.particles", "1204wellmana1", 1),
    ("data/hd/vfx/particles/objects/wells/mana_well_2/vfx_mana_well_2.particles", "1204wellmana2", 1),
    ("data/hd/vfx/particles/objects/wells/mana_well_3/vfx_mana_well_3.particles", "1204wellmana3", 1),
    ("data/hd/vfx/particles/objects/wells/mana_well_4/vfx_mana_well_4.particles", "1204wellmana4", 1),
    ("data/hd/vfx/particles/objects/wells/mana_well_5/vfx_mana_well_5.particles", "1204wellmana5", 1),
    ("data/hd/vfx/particles/objects/wells/jungle_heal_well/vfx_jungle_heal_well.particles", "1204welljungleheal", 1),
    ("data/hd/vfx/particles/objects/wells/hell_well/vfx_hell_well.particles", "1204wellhell", 1),
    ("data/hd/vfx/particles/objects/fountains/fountain/vfx_fountain_spray.particles", "1204wellfountainspray", 0),
    // Cairn Stones blue glow reference: shared VFX of `stone_alpha..lambda` (`OperateFn == 9`).
    ("data/hd/vfx/particles/objects/env_stone/stone_alpha/vfx_glow_light.particles", "1204stoneglowlight", 2),
    ("data/hd/vfx/particles/objects/env_stone/stone_alpha/vfx_stone_glow.particles", "1204stoneglow", 2),
    // Cairn Stones activation reference (0:00-0:52): sky lightning bolts & ground strikes
    // (`missiles.txt` 288 `cairnstones` -> `cairn_stones_bolt.json` + `cairnstonesground.json`).
    ("data/hd/vfx/particles/missiles/lightningbolt_big/lightning_bolt_big_cairn.particles", "1204cairnbolt", 0),
    ("data/hd/vfx/particles/missiles/lightning_strike/lightning_cairn.particles", "1204cairnground", 0),
    // Scripted quest objects and S2C 0x89 quest event VFX.
    ("data/hd/vfx/particles/objects/destructibles/duriel_portal/fx_durielportaldust.particles", "1204qdurieldust", 1),
    ("data/hd/vfx/particles/objects/env_manmade/soul_stone_forge/vfx_soul_stone_forge.particles", "1204qhellforge", 1),
    ("data/hd/vfx/particles/character/enemy/compellingorb/fx_compellingorb_idle.particles", "1204qcompellingorb", 0),
    ("data/hd/vfx/particles/objects/env_manmade/beneath_the_city_stairs/vfx_beneath_the_stairs.particles", "1204qsewerstairs", 1),
    ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_1/vfx_diabloe_seal_1.particles", "1204qseal1", 1),
    ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_2/vfx_diabloe_seal_2.particles", "1204qseal2", 1),
    ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_3/vfx_diabloe_seal_3.particles", "1204qseal3", 1),
    ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_4/vfx_diabloe_seal_4.particles", "1204qseal4", 1),
    ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_5/vfx_diabloe_seal_5.particles", "1204qseal5", 1),
    ("data/hd/vfx/particles/missiles/horadric_staff/fx_horadric_staff.particles", "1204evhoradricstaff", 0),
    ("data/hd/vfx/particles/missiles/smithholebirth/vfx_smithholebirth.particles", "1204evsmithholebirth", 0),
    ("data/hd/vfx/particles/missiles/smithholeneutral/vfx_smithholeneutral.particles", "1204evsmithholeneutral", 0),
    // Scripted quest events for Radament Hand of God and Tainted Sun Altar.
    ("data/hd/vfx/particles/overlays/common/handofgod/HandofGodMissile.particles", "1204evradamenthandofgod", 0),
    ("data/hd/vfx/particles/missiles/yellow_ball_glow_intro/vfx_yellowBall_glow_intro.particles", "1204evtaintedsunintro", 0),
    ("data/hd/vfx/particles/missiles/yellow_ball_glow_2/vfx_yellowBall_glow_2.particles", "1204evtaintedsunball", 0),
    // Endgame portals and Arcane Sanctuary teleporter pads.
    ("data/hd/vfx/particles/objects/waypoint_portals/arcane_sanctuary_portal/vfx_arcaneportal.particles", "1204arcaneportal", 2),
    ("data/hd/vfx/particles/objects/waypoint_portals/arcane_sanctuary_portal/vfx_arcaneportal_red.particles", "1204arcanepadred", 0),
    ("data/hd/vfx/particles/objects/waypoint_portals/arcane_sanctuary_portal/vfx_arcaneportal_red_rotated.particles", "1204arcanepadrot", 0),
    ("data/hd/vfx/particles/objects/dummy/hell_gate/FX_Hellgate.particles", "1204hellgate", 2),
    // Worldstone Chamber portal and Arcane Sanctuary Summoner floating runes.
    ("data/hd/vfx/particles/objects/dummy/final_portal/final_portal.particles", "1204finalportal", 2),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_1/vfx_arcanerune_1.particles", "1204arcanerune1", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_2/vfx_arcanerune_2.particles", "1204arcanerune2", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_3/vfx_arcanerune_3.particles", "1204arcanerune3", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_4/vfx_arcanerune_4.particles", "1204arcanerune4", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_5/vfx_arcanerune_5.particles", "1204arcanerune5", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_6/vfx_arcanerune_6.particles", "1204arcanerune6", 0),
    ("data/hd/vfx/particles/objects/vfx_only/arcane_rune_7/vfx_arcanerune_7.particles", "1204arcanerune7", 0),
    // Arreat Summit Ancients Altar, Frozen River Anya and Act III Gidbinn.
    ("data/hd/vfx/particles/objects/env_pillars/ancients_altar/vfx_ancient_altar.particles", "1204ancientaltar", 0),
    ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_spawn.particles", "1204anyafrozen", 0),
    ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_burst.particles", "evanyaburst", 0),
    ("data/hd/vfx/particles/objects/env_organic/gid_b_inn_decoy/vfx_gid_b_inn_decoy.particles", "1204gidbinn", 0),
    // Act I-V scripted quest setpiece event missiles (`missiles.txt` / `missiles.json`).
    ("data/hd/vfx/particles/missiles/light_beams/FX_light_beams_missiles.particles", "evdenlight", 0),
    ("data/hd/vfx/particles/missiles/yellow_ball_glow_intro/vfx_yellowBall_glow_light.particles", "evtaintedsunlight", 0),
    ("data/hd/vfx/particles/missiles/lightning_strike/LightningStrike.particles", "evhoradriclightning", 0),
    ("data/hd/vfx/particles/missiles/soul_forge_shard/vfx_soul_forge_shard.particles", "evhellforgeshard", 0),
    ("data/hd/vfx/particles/missiles/soul_forge_rising_soul/soul_forge_rising_soul.particles", "evhellforgesoul", 0),
    ("data/hd/vfx/particles/missiles/expansion_icecavequest_magic/vfx_expansion_icecavequest_magic.particles", "evanyamagic", 0),
    ("data/hd/vfx/particles/missiles/anyasteam_1/vfx_anyasteam_1.particles", "evanyasteam", 0),
    ("data/hd/vfx/particles/character/enemy/ancientbarb1/vfx_ancientbarb_ancientCore.particles", "evancientcore", 0),
];
/// Owner rotation the pack records with (`town_portal.json` `rotationOverride`, the camp objects' value).
const PACK_Q: [f32; 4] = [0.0, 0.3826834, 0.0, 0.9238795];
const REPORT: &str = "objfx-report.json";

pub fn enabled() -> bool {
    std::env::var("D2R_OBJECT_FX").map_or(true, |v| v != "0")
}

/// Round 1319c shrine programs (bundle keys `1319*`). `D2R_SHRINE_FX=0` leaves them out of the catalogue (the town
/// portal and the Den shrine stay).
pub fn shrines_enabled() -> bool {
    std::env::var("D2R_SHRINE_FX").map_or(true, |v| v != "0")
}

/// Round 1319h red portal programs (bundle keys `*portal_h`). `D2R_RED_PORTAL_FX=0` leaves them out of the catalogue.
pub fn red_portals_enabled() -> bool {
    std::env::var("D2R_RED_PORTAL_FX").map_or(true, |v| v != "0")
}

/// Respawn dynamic server-object VFX & light-only sims when a shrine or well refills
/// (`Opened/Operating -> Neutral`, `*state != 0 && mode == 0`) so finite or killed root spawners cleanly restart
/// with zero duplicate serials. Off: `D2R_OBJECT_REFILL_RESPAWN=0`.
pub fn object_refill_respawn_on() -> bool {
    std::env::var("D2R_OBJECT_REFILL_RESPAWN").map_or(true, |v| v.trim() != "0")
}

/// Refilling Shrine reference: `vfx_forest_altar.particles` (key `1204forestaltar`) in the
/// server-object catalogue with multi-state capacity. `D2R_FOREST_ALTAR_FX=0` leaves it out.
pub fn forest_altar_fx_enabled() -> bool {
    std::env::var("D2R_FOREST_ALTAR_FX").map_or(true, |v| v != "0")
}

/// The overlay an unused magic shrine shows above itself, by its shrines.txt code (the 0x51
/// interact type), as overlay.txt row and HD definition.
///
/// Source: the classic object table gives a shrine object, while it is in mode 0, the overlay of its type plus the
/// shimmer row 57 (`shrine_shimmer00`), and removes both when it operates. The code -> overlay pairs 12 -> 65 (`shrine_skill`) and 15 -> 68
/// (`shrine_experience`) are read there; the other eight follow the matching names of shrines.txt and overlay.txt
/// (HYPOTHESIS). The shimmer has no installed HD definition (`data/hd/overlays/common/shrine_shimmer00.json` is not in
/// the CASC listing), so it is not drawn. Health, mana and the other codes carry no type overlay.
pub const SHRINE_ICONS: [(u8, &str); 10] = [
    (6, "shrine_armor"),
    (7, "shrine_combat"),
    (8, "shrine_resist_fire"),
    (9, "shrine_resist_cold"),
    (10, "shrine_resist_lightning"),
    (11, "shrine_resist_poison"),
    (12, "shrine_skill"),
    (13, "shrine_mana_regen"),
    (14, "shrine_stamina"),
    (15, "shrine_experience"),
];

/// The HD overlay definition shown above an unused shrine of `code` ([`SHRINE_ICONS`]).
pub fn shrine_icon(code: u8) -> Option<&'static str> {
    let name = SHRINE_ICONS.iter().find(|r| r.0 == code)?.1;
    crate::world_frame::unit_overlay::HOLDS.iter().find(|a| a.name == name).map(|a| a.definition)
}

/// HD units per classic overlay height unit: sqrt(6) / 24.
const HD_PER_OVERLAY_HEIGHT: f32 = 0.102_062_07;

/// The classic
/// overlay constructor stores overlay.txt `Yoffset` plus a height column in the overlay record; an object (unit type
/// 2) takes `Height1`. The HD overlay placement translates the entity by `-record * sqrt(6) / 24` on the up axis.
/// `terms` is `Yoffset + Height1`: the shrine type rows (Height1 14) draw 1.43 HD lower.
/// `D2R_OBJECT_OVERLAY_HEIGHT=0`: no translation.
pub fn object_overlay_lift_hd(terms: i32) -> f32 {
    if std::env::var("D2R_OBJECT_OVERLAY_HEIGHT").is_ok_and(|v| v.trim() == "0") {
        return 0.;
    }
    -(terms as f32) * HD_PER_OVERLAY_HEIGHT
}

/// Overlay.txt `Yoffset + Height1` by lowercase `overlay` name (rows with a blank name are skipped).
pub fn overlay_object_terms(text: &str) -> Result<BTreeMap<String, i32>, String> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().ok_or("overlay.txt is empty")?.split('\t').map(str::trim).collect();
    let col = |name: &str| header.iter().position(|h| h.eq_ignore_ascii_case(name)).ok_or_else(|| format!("overlay.txt has no {name} column"));
    let (name, y, h1) = (col("overlay")?, col("Yoffset")?, col("Height1")?);
    let mut out = BTreeMap::new();
    for line in lines {
        let cells: Vec<&str> = line.split('\t').collect();
        let Some(key) = cells.get(name).map(|c| c.trim()).filter(|c| !c.is_empty()) else { continue };
        let n = |i: usize| cells.get(i).and_then(|c| c.trim().parse::<i32>().ok()).unwrap_or(0);
        out.entry(key.to_ascii_lowercase()).or_insert(n(y) + n(h1));
    }
    Ok(out)
}

/// `D2R_SHRINE_ICON=0`: unused shrines show no type overlay.
pub fn shrine_icons_on() -> bool {
    std::env::var("D2R_SHRINE_ICON").map_or(true, |v| v.trim() != "0")
}

/// Placement id flag of a shrine type overlay (beside [`DYN_ID`], so the object host still recognises it).
const ICON_ID: u64 = 0x4000_0000_0000_0000;

/// Round 1319d test filter: `D2R_OBJECT_FX_ONLY=<key>,<key>` loads only these bundle keys of [`PROGRAMS`]
/// (unset: every program). The scene start builds a render pipeline for every pair of the catalogue, so a test that
/// places a few objects loads only their programs (client-doors `--part`).
fn only(key: &str) -> bool {
    std::env::var("D2R_OBJECT_FX_ONLY").map_or(true, |v| v.split(',').any(|k| k.trim() == key))
}

/// Round 1319i (int dx12 start stall): the object programs come in two prepared entries.
/// - `objfx[-lit]` (`shrines` false): the programs whose bundle key does not start with `1319` (the town portal and
///   the Den shrine). Small; converted before the first frame when missing, as in int.
/// - `objshrine[-lit]` (`shrines` true): the round 1319c shrine programs (keys `1319*`, about 0.55 GiB and 14k
///   files). A cached entry loads with the catalogue. A missing one is converted on a low-priority background thread
///   and its programs load from the next start ([`extend_catalogue`]): int converted it inline before the first
///   frame, and every dx12 launch ended at its cap during the write, before the entry was published.
pub struct ObjectFxPrep {
    pub lit: bool,
    pub shrines: bool,
}

impl ObjectFxPrep {
    fn wants(&self, key: &str) -> bool {
        key.starts_with("1319") == self.shrines
    }
}

impl Preparer for ObjectFxPrep {
    fn kind(&self) -> String {
        match (self.shrines, self.lit) {
            (false, true) => "objfx-lit".into(),
            (false, false) => "objfx".into(),
            (true, true) => "objshrine-lit".into(),
            (true, false) => "objshrine".into(),
        }
    }
    fn version(&self) -> u32 {
        // objfx 4: round 1319i, the shrine programs moved to objshrine (version 3 held all 82).
        // objfx 5 / objshrine 2: round 1319j, one in-entry pack per bundle.
        // objfx 7 / objshrine 3: door round 1319h on top (red portal programs, the ObjectHost
        // pack host, the holy shrine at Operating; 6 was the unified entry of the door lane).
        // objshrine 4: round 1319l, slots of every object state (state_hosts, shrine entry only; the base
        // entry is unchanged at 7, its portals stay single-state).
        // objfx 8: the ten shrine type overlay programs.
        // objfx 24 / objshrine 8: drharro Batch 16B WaterMaterial wells + Batch 18 cyclic Light.Color bind
        // + Batch 19 GR2 StandardMaterial AlbedoTexture (`vfx_smithholebirth`/`vfx_smithholeneutral`) and 0->1
        // `__a_ObjectState` transition retry (80/80 shrines; all 11 ord22 quest `.particles` covered without duplication).
        // objfx 25 / objshrine 9: drharro Batch 21 write GR2 `WaterMaterial` RGBA tint (`water_tint`)
        // to `raw[64..80]` (`sample[112..128]`, `Color.Color`) via `ConversionConfig` and persist `waterTint1204` in
        // `effect.json` for live `native_particles` simulation (fixes white Health/Mana Shrine liquid bowls).
        // objfx 26 / objshrine 10: drharro Batch 23 (int-z23 renumbered above Batch 21) install
        //     CParticleAttributeDeclaration bool defaults (`__a_Health/Mana = true` on Health Shrines) + respect
        //     PopcornFX semantic 2 (`Enabled`) in `live_particles::convert_rows`.
        // objfx 27 / objshrine 11: well 1208 exported attributes take the effect's own
        //     CParticleAttributeDeclaration default ahead of the layer compile cache (`decl_first`: per-well
        //     liquid StartingPosition / LiquidStartingScale instead of the shared template values; the off switch
        //     `D2R_PVM_DECL_FIRST=0` packs under its own key).
        // objfx 28: include the Chronicle town portal alongside the base program.
        // objfx 29: include Act I-V scripted quest setpiece missile effects (Den light shaft, Tainted Sun light,
        //     Horadric Staff lightning, Hellforge Soulstone shards & rising souls, Anya thaw magic/steam, Ancients core).
        // objfx 30: enable Diablo_Default_Mesh adapter + modes 3/4 capacity for Hellforge quest effects and include
        //     Anya's thaw burst (`fx_anya_yet_again_burst.particles`).
        if self.shrines { 11 } else { 30 }
    }
    fn label(&self) -> String {
        if self.shrines { "server shrine particles".into() } else { "server object particles".into() }
    }
    fn params(&self) -> Vec<u8> {
        let files = if bundle_packs_enabled() { "" } else { " objpack-j-off" };
        let host = if object_host_enabled() { "" } else { " object-host-h-off" };
        let host = format!("{host}{}", if !self.shrines || state_capacity_enabled() { "" } else { " object-states-l-off" });
        let pair = if self.shrines { "" } else { crate::map_particles::shrinepair::params() };
        let omit = if !self.shrines && std::env::var("D2R_OBJFX_OMIT_UNPORTED").is_ok_and(|v| v.trim() == "0") { " objfx-omit-off" } else { "" };
        let std_alb = if !self.shrines && !standard_mesh_albedo_on() { " objfx-stdalb-off" } else { "" };
        let trans = if !object_transition_enabled() { " objfx-trans-off" } else { "" };
        let soft_bb = crate::map_particles::castapi::druid::soft_billboard_params();
        format!("{}{}{}{files}{host}{pair}{omit}{std_alb}{trans}{soft_bb}", d2r_particles::pvm::bind::shape_frame_tag(), d2r_particles::pvm::bind::decl_first_tag(), crate::prepared::packaging::pack_rev_tag()).into_bytes() // Native vector field / soft ribbon pair (empty when both are off)
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> d2r_assets::Result<()> {
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let s = packaging::Session::new(input, if self.shrines { "objshrine" } else { "objfx" })?;
        let omit_flag = std::env::var("D2R_OBJFX_OMIT_UNPORTED").map_or(true, |v| v.trim() != "0");
        let omit_unported = !self.shrines && omit_flag;
        // The camp object settings (camp_fx `specs` / `pack_options`): shrines keep GR2 `WaterMaterial`
        // meshes tinted via `packaging::water_tint` while omitting `Diablo_Liquid.pkma` splashes.
        let base_options = packaging::PackOptions {
            soft_all_records: true,
            soft_billboards: crate::map_particles::castapi::druid::soft_billboard_on(),
            painted_meshes: true,
            axial_quads: true,
            omit_standard_mesh: omit_unported,
            omit_liquid: omit_flag,
            standard_mesh_albedo: !self.shrines && standard_mesh_albedo_on(),
            ..Default::default()
        };
        let mut report = Vec::new();
        for &(source, key, state) in PROGRAMS.iter().filter(|p| self.wants(p.1)) {
            let spec = packaging::EffectSpec {
                key: key.into(),
                source: source.into(),
                frames: 600,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    owner_q: Some(PACK_Q),
                    object_state: Some(state),
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: self.lit,
                withhold_capsule_quads: false,
            };
            // slots for the layers that live only under another object state (state_hosts).
            // `1204*` non-icon, non-missile object VFX (forest_altar, wells, Cairn Stones, quest props) need Neutral/Operating/Opened.
            let multi_state = self.shrines
                || (key.starts_with("1204") && !key.starts_with("1204icon") && !key.starts_with("1204cairn") && !key.starts_with("1204ev"));
            let states: &[i32] = if key == "1204qhellforge" { &HELLFORGE_OBJECT_STATES } else { &OBJECT_STATES };
            let is_shrine_icon = crate::map_particles::shrinepair::pair(source);
            let is_horadric = is_horadric_staff_fx(source);
            let is_duriel_dust = is_duriel_portal_dust_fx(source);
            let default_mesh_adapter = uses_default_mesh_adapter(source) || is_horadric;
            let mana_ctx = source.eq_ignore_ascii_case(crate::world_frame::unit_overlay::MANA_SHRINE_PROGRAM)
                && crate::world_frame::unit_overlay::mana_shrine_context_on();
            let options = packaging::PackOptions {
                capacity_hosts: if multi_state { state_hosts_for(&spec.sim, state, false, states) } else { Vec::new() },
                default_billboard_mode0: is_shrine_icon || is_horadric || is_duriel_dust,
                default_mesh_adapter,
                host: if mana_ctx {
                    Some(packaging::SimulationHost(std::sync::Arc::new(ObjectHost { sim: spec.sim.clone(), update_context: true, transition_to: None })))
                } else {
                    None
                },
                ..base_options.clone()
            };
            // a program refused by the default host for a probe host function (`xform_w2l`), a
            // verified reference stub (`view.axisSide`), or an unported `dxformdt_l2w` mask on a static object (wells)
            // packs again under the cast host rule (`ObjectHost`).
            // A program whose layers only fire on an `__a_ObjectState` edge (`__e_State1_Enter`,
            // e.g. `inner_hell_magic_shrine_2`, `outer_shrine_hell_2`, `shrine_wilderness_exp_1`) produces 0 samples
            // under a constant state; retry once with a `0 -> 1` state transition at frame 5.
            let first = pack_object_bundle(&s, &spec, &options, out);
            let (spec, options, host_note, first) = match first {
                Err(e) if object_host_enabled() && (e.0.contains("new_host") || e.0.contains("need allow_reference_stubs") || e.0.contains("unported particle functions") || e.0.contains("dxformdt_l2w")) => {
                    let spec = packaging::EffectSpec { sim: InstanceConfig { allow_reference_stubs: true, ..spec.sim.clone() }, ..spec };
                    let options = packaging::PackOptions {
                        host: Some(packaging::SimulationHost(std::sync::Arc::new(ObjectHost { sim: spec.sim.clone(), update_context: mana_ctx, transition_to: None }))),
                        capacity_hosts: if multi_state { state_hosts_for(&spec.sim, state, true, states) } else { Vec::new() },
                        ..options.clone()
                    };
                    let again = pack_object_bundle(&s, &spec, &options, out);
                    (spec, options, Some(e.0), again)
                }
                Err(e) if object_transition_enabled() && !is_light_only_object_fx(source) && e.0.contains("no renderable mesh/billboard samples") => {
                    let trans_sim = InstanceConfig { object_state: Some(0), ..spec.sim.clone() };
                    let spec = packaging::EffectSpec { sim: trans_sim.clone(), ..spec };
                    let options = packaging::PackOptions {
                        host: Some(packaging::SimulationHost(std::sync::Arc::new(ObjectHost { sim: trans_sim, update_context: mana_ctx, transition_to: Some(1) }))),
                        capacity_hosts: if multi_state { state_hosts_for(&spec.sim, 0, true, states) } else { Vec::new() },
                        ..options.clone()
                    };
                    let again = pack_object_bundle(&s, &spec, &options, out);
                    (spec, options, Some(format!("0->1 state-enter retry after: {}", e.0)), again)
                }
                other => (spec, options.clone(), None, other),
            };
            let note = |mut v: Value| {
                if let Some(h) = &host_note {
                    v["host1319h"] = json!(format!("cast host rule (HYPOTHESIS); default host refused: {h}"));
                }
                v
            };
            match first {
                Ok(n) => report.push(note(json!({"key": key, "source": source, "records": n}))),
                Err(e) if self.lit => {
                    let unlit = packaging::EffectSpec { key: format!("{key}-unlit"), lit: false, ..spec.clone() };
                    match pack_object_bundle(&s, &unlit, &options, out) {
                        Ok(n) => report.push(note(json!({"key": key, "bundle": format!("fx-{}", unlit.key), "source": source, "records": n, "lit_refused": e.0}))),
                        Err(e2) => report.push(note(json!({"key": key, "source": source, "refused": e2.0, "lit_refused": e.0}))),
                    }
                }
                Err(e) => report.push(note(json!({"key": key, "source": source, "refused": e.0}))),
            }
        }
        s.write_textures(out)?;
        out.put(REPORT, serde_json::to_vec_pretty(&report).map_err(|e| d2r_assets::Error(e.to_string()))?)
    }
}

/// a packaging bundle is ~200 small files per program (record folders of
/// mesh-preview, sidecars, samplers), and the shrine entry ~14k files. A cold publish paid one file create each;
/// clientload measured single creates of 50-61 s on this host's C: during a 16k-file copy. Each bundle is now
/// written as one in-entry pack `bundles/fx-<key>.pack` (cpack, [`crate::map_particles::pack::entry_pack`],
/// the layout cast uses since start): same bytes, read through `pack` by every bundle reader. The
/// textures and the report stay single files. `D2R_OBJECT_PACKED=0`: the bundle files as before (another entry:
/// the switch is part of the parameters). Entries of the older layout are other versions and convert again.
pub const PACKED_OBJECTS_ENV: &str = "D2R_OBJECT_PACKED";
pub fn bundle_packs_enabled() -> bool {
    std::env::var(PACKED_OBJECTS_ENV).map_or(true, |v| v.trim() != "0")
}

/// [`packaging::pack_with`] into a scratch set, written as the bundle's in-entry pack (streamed into the
/// conversion folder at once); with the packs off, straight into `out`.
fn pack_object_bundle(s: &packaging::Session, spec: &packaging::EffectSpec, opt: &packaging::PackOptions, out: &mut Outputs) -> d2r_assets::Result<usize> {
    if !bundle_packs_enabled() {
        return packaging::pack_with(s, spec, opt, out);
    }
    let mut one = Outputs::default();
    let n = packaging::pack_with(s, spec, opt, &mut one)?;
    let rel = format!("bundles/fx-{}", spec.key);
    let pack = crate::map_particles::pack::entry_pack(&rel, &one.into_files()).map_err(|e| d2r_assets::Error(format!("{rel}: pack: {e}")))?;
    out.put_streamed(&format!("{rel}.pack"), pack)?;
    Ok(n)
}

/// Round 1319l (sewer basin, GPU portals_h3: no flame live): a pack records one `__a_ObjectState`
/// (`PROGRAMS`), and a renderer whose layer never lives in that state gets no slot, so the live simulation of the
/// other states had nothing to draw into (`shrine_magic_sewer_2` packs at Operating; its flames, light and glow live
/// in Neutral only, `probe_host_programs`). The pack now also runs the program under the other object states
/// (0, 1 and 2: the object modes the server sends a shrine, HOST POLICY) as capacity hosts
/// (`PackOptions::capacity_hosts`, prep wristcap): each non-ribbon renderer gets as many slots as its layer
/// had live particles at once under any of them. The capture samples stay those of the packed state. Same
/// simulation rule as the pack (the default instance, or the round 1319h cast rule). `D2R_OBJECT_STATES=0`: one
/// state as before (another entry). Shrine entry only: on the base entry the portal records grew
/// 16.3 -> 170.5 MiB (town portal 215 records, RedVersion 416) and that entry blocks the world open, so the portals
/// stay single-state (their opening state 1 is open work, a smaller capacity rule first).
pub const STATES_ENV: &str = "D2R_OBJECT_STATES";
pub const OBJECT_STATES: [i32; 3] = [0, 1, 2];
/// Hellforge (`soul_stone_forge`) adds smash modes 3 (`__e_Special0`) and 4 (`__e_Special1`).
pub const HELLFORGE_OBJECT_STATES: [i32; 5] = [0, 1, 2, 3, 4];

/// Object programs whose `Diablo_Default_Mesh.pkma` renderers bind through the default mesh adapter:
/// shrine overlays plus Hellforge anvil/shard/rising-soul quest VFX.
pub fn uses_default_mesh_adapter(source: &str) -> bool {
    crate::map_particles::shrinepair::pair(source)
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/objects/env_manmade/soul_stone_forge/vfx_soul_stone_forge.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/soul_forge_shard/vfx_soul_forge_shard.particles")
        || source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/soul_forge_rising_soul/soul_forge_rising_soul.particles")
}

pub fn state_capacity_enabled() -> bool {
    std::env::var(STATES_ENV).map_or(true, |v| v.trim() != "0")
}

/// The capacity hosts of a pack at `packed` over `states` (empty when off).
fn state_hosts_for(sim: &d2r_particles::pvm::InstanceConfig, packed: i32, cast_rule: bool, states: &[i32]) -> Vec<packaging::SimulationHost> {
    if !state_capacity_enabled() {
        return Vec::new();
    }
    states
        .iter()
        .filter(|&&s| s != packed)
        .map(|&s| packaging::SimulationHost(std::sync::Arc::new(StateCapacity { sim: d2r_particles::pvm::InstanceConfig { object_state: Some(s), ..sim.clone() }, cast_rule })))
        .collect()
}

/// The capacity hosts of a pack at `packed` (empty when off).
fn state_hosts(sim: &d2r_particles::pvm::InstanceConfig, packed: i32, cast_rule: bool) -> Vec<packaging::SimulationHost> {
    state_hosts_for(sim, packed, cast_rule, &OBJECT_STATES)
}

/// Expose multi-state capacity hosts (0/1/2) for `camp_fx`'s `1137wpfire` so waypoint Operating
/// (`__e_Operating`, state 1) taller initial flame burst gets its particle slots.
pub(crate) fn waypoint_state_hosts(sim: &d2r_particles::pvm::InstanceConfig, packed: i32) -> Vec<packaging::SimulationHost> {
    state_hosts(sim, packed, false)
}

struct StateCapacity {
    sim: d2r_particles::pvm::InstanceConfig,
    cast_rule: bool,
}

impl packaging::EffectSimulation for StateCapacity {
    fn instance(&self, program: std::sync::Arc<d2r_particles::pvm::EffectProgram>) -> Result<d2r_particles::pvm::EffectInstance, String> {
        if self.cast_rule {
            new_probe_host_object(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
        } else {
            d2r_particles::pvm::EffectInstance::new(program, self.sim.clone()).map_err(|e| format!("{e:?}"))
        }
    }
    fn label(&self) -> String {
        format!("object_l state capacity, {} rule, sim {:?}", if self.cast_rule { "cast instance" } else { "default" }, self.sim)
    }
}

/// Retry 0-sample object programs with a `0 -> 1` `__a_ObjectState` transition
/// (`__e_State1_Enter`, e.g. Hell & Act V magic shrines). Off: `D2R_OBJECT_STATE_TRANSITION=0`.
pub fn object_transition_enabled() -> bool {
    std::env::var("D2R_OBJECT_STATE_TRANSITION").map_or(true, |v| v.trim() != "0")
}

/// Bind GR2 `StandardMaterial` `AlbedoTexture` on `Diablo_Standard_Mesh.pkma`
/// object meshes (`vfx_smithholebirth`, `vfx_smithholeneutral`). Off: `D2R_STANDARD_MESH_ALBEDO=0`.
pub fn standard_mesh_albedo_on() -> bool {
    std::env::var("D2R_STANDARD_MESH_ALBEDO").map_or(true, |v| v.trim() != "0")
}

/// Round 1319h pack host of an object program that the default host refuses: the instance rule of the live casts
/// (`cast::new_instance`): probe host functions under the cast probe_host profile (mask 107 history rows
/// from the owner poses, equal birth), the verified reference stub `view.axisSide` as the reference probe's zero
/// write. Static owner (the pack's owner rotation, no pose track), like the default host. Running a shrine under the
/// cast profile is a HYPOTHESIS (the approved casters were played from captures; no shrine capture exists).
struct ObjectHost {
    sim: d2r_particles::pvm::InstanceConfig,
    update_context: bool,
    transition_to: Option<i32>,
}

impl packaging::EffectSimulation for ObjectHost {
    fn instance(&self, program: std::sync::Arc<d2r_particles::pvm::EffectProgram>) -> Result<d2r_particles::pvm::EffectInstance, String> {
        let mut inst = new_probe_host_object(program, self.sim.clone()).map_err(|e| format!("{e:?}"))?;
        if self.update_context {
            inst.set_update_context(d2r_particles::pvm::runtime::UpdateContext::Update);
        }
        Ok(inst)
    }
    fn before_frame(&self, inst: &mut d2r_particles::pvm::EffectInstance, frame: usize) {
        if let Some(to) = self.transition_to
            && frame == 5
        {
            inst.cfg.object_state = Some(to);
        }
    }
    fn label(&self) -> String {
        format!("object_h cast instance rule, static owner, update_ctx {}, transition {:?}, sim {:?}", self.update_context, self.transition_to, self.sim)
    }
    fn reseeded(&self, root_word: u32) -> Option<packaging::SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(packaging::SimulationHost(std::sync::Arc::new(Self { sim, update_context: self.update_context, transition_to: self.transition_to })))
    }
}

/// Bind `objfx` + `objshrine` directly in memory via `direct` (zero
/// 600-frame `.pack` files on disk, zero background shrine bake delay). Off: `D2R_OBJECT_DIRECT_PVM=0`
/// (or `D2R_CAST_DIRECT_PVM=0`).
pub const DIRECT_PVM_ENV: &str = "D2R_OBJECT_DIRECT_PVM";
pub fn direct_pvm_on() -> bool {
    crate::prepared::packaging::direct::direct_pvm_on()
        && std::env::var(DIRECT_PVM_ENV).map_or(true, |v| v.trim() != "0")
}

/// Defer non-portal server object & shrine direct PVM programs until first placed in the world.
/// On by default (`D2R_OBJECT_LAZY_BIND=0` restores eager binding of all 153 object programs at startup).
pub const LAZY_BIND_ENV: &str = "D2R_OBJECT_LAZY_BIND";

pub fn lazy_bind_on() -> bool {
    lazy_bind_mode(std::env::var(LAZY_BIND_ENV).ok().as_deref())
}

fn lazy_bind_mode(v: Option<&str>) -> bool {
    !v.is_some_and(|s| s.trim() == "0")
}

fn is_eager_object_key(key: &str) -> bool {
    matches!(
        key,
        "1314townportal" | "chronicleportal" | "redportal_h" | "redversionportal_h" | "1314shrinecave1"
    )
}

fn program_allowed(key: &str) -> bool {
    !((key.ends_with("portal_h") && !red_portals_enabled())
        || (key.starts_with("1319") && !shrines_enabled())
        || (key == "1204forestaltar" && !forest_altar_fx_enabled())
        || !only(key))
}

static LAZY_LIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static LAZY_FAILED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

fn bind_one_direct_entry(
    session: &crate::prepared::packaging::direct::DirectSession,
    source: &str,
    key: &str,
    state: i32,
    lit: bool,
    omit_unported_env: bool,
    use_object_host: bool,
    base_options: &packaging::PackOptions,
) -> (Result<std::sync::Arc<ParticleEffect>, String>, Vec<String>) {
    use crate::prepared::packaging::direct::bind_direct_effect_in;
    use d2r_particles::pvm::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule};
    let is_shrine = key.starts_with("1319");
    let ns = if is_shrine { "objshrine" } else { "objfx" };
    let name = source.rsplit('/').next().unwrap_or(source);
    let sim = InstanceConfig {
        seed: SeedPolicy::Native { root_word: 0 },
        slot_rule: SlotRule::ReferenceAddsSlot,
        owner_q: Some(PACK_Q),
        object_state: Some(state),
        ..Default::default()
    };
    let spec = packaging::EffectSpec {
        key: key.into(),
        source: source.into(),
        frames: 1,
        sim: sim.clone(),
        soft_ps: true,
        atlas_screen_aligned: false,
        lit,
        withhold_capsule_quads: false,
    };
    let is_shrine_icon = crate::map_particles::shrinepair::pair(source);
    let is_horadric = is_horadric_staff_fx(source);
    let is_duriel_dust = is_duriel_portal_dust_fx(source);
    let default_mesh_adapter = uses_default_mesh_adapter(source) || is_horadric;
    let omit_unported = !is_shrine && omit_unported_env;
    let options = packaging::PackOptions {
        default_billboard_mode0: is_shrine_icon || is_horadric || is_duriel_dust,
        default_mesh_adapter,
        omit_standard_mesh: omit_unported,   // Shrines keep GR2 WaterMaterial tinted via water_tint; wells omit unported Standard_Mesh
        omit_liquid: omit_unported_env,          // Omit Diablo_Liquid.pkma on shrines & base objects
        ..base_options.clone()
    };
    let mut job_lines = Vec::new();
    // Bind effect (with exact lit -> unlit fallback as ObjectFxPrep).
    let bound = match bind_direct_effect_in(session, &spec, &options, None, ns) {
        Ok(e) => Ok((e, None)),
        Err(e) if lit => {
            let unlit = packaging::EffectSpec { key: format!("{key}-unlit"), lit: false, ..spec.clone() };
            match bind_direct_effect_in(session, &unlit, &options, None, ns) {
                Ok(e2) => Ok((e2, Some(e.0))),
                Err(e2) => Err(e2.0),
            }
        }
        Err(e) => Err(e.0),
    };
    let result = match bound {
        Ok((e, lit_refused)) => {
            // Zero-tick EffectInstance check to enforce exact ObjectHost + dxformdt_l2w ProbeHost parity.
            let prog = e.direct_pvm.as_ref().map(|d| d.program.clone());
            let inst_ok = match prog {
                Some(program) => {
                    if use_object_host && program_uses_dxformdt_l2w(&program) {
                        let cfg = InstanceConfig { allow_reference_stubs: true, ..sim };
                        match new_probe_host_object(program, cfg) {
                            Ok(_) => Ok(Some("cast host rule (HYPOTHESIS); program uses dxformdt_l2w".into())),
                            Err(e2) => Err(e2.0),
                        }
                    } else {
                        match EffectInstance::new(program.clone(), sim.clone()) {
                            Ok(_) => Ok(None),
                            Err(err) if use_object_host && (err.0.contains("new_host") || err.0.contains("need allow_reference_stubs") || err.0.contains("unported particle functions") || err.0.contains("dxformdt_l2w")) => {
                                let cfg = InstanceConfig { allow_reference_stubs: true, ..sim };
                                match new_probe_host_object(program, cfg) {
                                    Ok(_) => Ok(Some(format!("cast host rule (HYPOTHESIS); default host refused: {}", err.0))),
                                    Err(e2) => Err(e2.0),
                                }
                            }
                            Err(err) => Err(err.0),
                        }
                    }
                }
                None => Ok(None),
            };
            match inst_ok {
                Ok(host_note) => {
                    if let Some(why) = lit_refused {
                        job_lines.push(format!("clientportal object effect {name} packed UNLIT ({why})"));
                    }
                    if let Some(why) = host_note {
                        job_lines.push(format!("clientportal object effect {name} packed under the object host: {why}"));
                    }
                    job_lines.push(format!("clientportal object effect {name} loaded ({} template records, direct {ns})", e.records.len()));
                    Ok(e)
                }
                Err(why) => {
                    job_lines.push(format!("clientportal object effect {name} WITHHELD (direct: {why})"));
                    Err(why)
                }
            }
        }
        Err(why) => {
            if is_light_only_object_fx(source) {
                job_lines.push(format!("clientportal object effect {name} light-only: no particle bundle (direct: {why}); its GeometryLight layers are admitted by object_lights"));
            } else {
                job_lines.push(format!("clientportal object effect {name} WITHHELD (direct: {why})"));
            }
            Err(why)
        }
    };
    (result, job_lines)
}

/// Bind one server object or shrine program from [`PROGRAMS`] on demand via direct PVM.
/// Returns `None` if `source` is not a known/allowed [`PROGRAMS`] entry.
pub fn bind_one_direct(root: &Path, source: &str, lit: bool) -> Option<Result<std::sync::Arc<ParticleEffect>, String>> {
    let norm = source.replace('\\', "/").to_ascii_lowercase();
    let &(prog_source, key, state) = PROGRAMS
        .iter()
        .find(|&&(p, k, _)| program_allowed(k) && p.eq_ignore_ascii_case(&norm))?;
    let legacy = root.join(".local/extracted");
    let session = match crate::prepared::packaging::direct::DirectSession::shared(&legacy) {
        Ok(s) => s,
        Err(e) => return Some(Err(format!("direct session: {}", e.0))),
    };
    let base_options = packaging::PackOptions {
        soft_all_records: true,
        soft_billboards: crate::map_particles::castapi::druid::soft_billboard_on(),
        painted_meshes: true,
        axial_quads: true,
        ..Default::default()
    };
    let omit_unported_env = std::env::var("D2R_OBJFX_OMIT_UNPORTED").map_or(true, |v| v.trim() != "0");
    let (res, _) = bind_one_direct_entry(
        &session,
        prog_source,
        key,
        state,
        lit,
        omit_unported_env,
        object_host_enabled(),
        &base_options,
    );
    Some(res)
}

fn ensure_lazy_program(streamer: &mut ParticleStreamer, root: Option<&Path>, filename: &str, lines: &mut Vec<String>) {
    if !direct_pvm_on() || !lazy_bind_on() {
        return;
    }
    let cat_key = filename.replace('\\', "/").to_ascii_lowercase();
    if streamer.catalogue.effects.contains_key(&cat_key) {
        return;
    }
    if LAZY_FAILED.lock().unwrap_or_else(|p| p.into_inner()).contains(&cat_key) {
        return;
    }
    let Some(root) = root else { return };
    let lit = LAZY_LIT.load(std::sync::atomic::Ordering::Relaxed);
    let t0 = std::time::Instant::now();
    let Some(res) = bind_one_direct(root, &cat_key, lit) else { return };
    match res {
        Ok(effect) => {
            lines.push(format!(
                "clientportal object effect {} lazy direct bind ({} records) in {:.1} ms",
                filename.rsplit('/').next().unwrap_or(filename),
                effect.records.len(),
                t0.elapsed().as_secs_f64() * 1000.0
            ));
            let mut effects = streamer.catalogue.effects.clone();
            effects.insert(cat_key.clone(), effect.clone());
            streamer.catalogue = std::sync::Arc::new(Catalogue { effects });
            if let Some(n) = streamer.native.as_mut() {
                n.ensure_registered(&cat_key, effect.clone());
            }
            crate::map_particles::cast::enqueue_lazy_effect(cat_key, effect);
        }
        Err(why) => {
            LAZY_FAILED.lock().unwrap_or_else(|p| p.into_inner()).insert(cat_key);
            lines.push(format!(
                "clientportal object effect {} lazy direct bind WITHHELD ({why})",
                filename.rsplit('/').next().unwrap_or(filename)
            ));
        }
    }
}

/// Bind wanted server object & shrine programs directly from CASC in parallel (zero `.pack` files).
/// With lazy binding enabled (default), only universal portals and the Act I cave shrine bind at startup;
/// all other entries in [`PROGRAMS`] bind on demand when first placed.
fn extend_catalogue_direct(cat: &mut Catalogue, root: &Path, lit: bool, lazy_active: bool) -> Vec<String> {
    use crate::prepared::packaging::direct::DirectSession;
    let t0 = std::time::Instant::now();
    LAZY_LIT.store(lit, std::sync::atomic::Ordering::Relaxed);
    LAZY_FAILED.lock().unwrap_or_else(|p| p.into_inner()).clear();
    let legacy = root.join(".local/extracted");
    let session = match DirectSession::shared(&legacy) {
        Ok(s) => s,
        Err(e) => return vec![format!("clientportal object effects WITHHELD (direct session: {})", e.0)],
    };
    let base_options = packaging::PackOptions {
        soft_all_records: true,
        soft_billboards: crate::map_particles::castapi::druid::soft_billboard_on(),
        painted_meshes: true,
        axial_quads: true,
        ..Default::default()
    };
    let omit_unported_env = std::env::var("D2R_OBJFX_OMIT_UNPORTED").map_or(true, |v| v.trim() != "0");
    let use_object_host = object_host_enabled();
    let all_allowed: Vec<(&'static str, &'static str, i32)> = PROGRAMS
        .iter()
        .copied()
        .filter(|&(_, key, _)| program_allowed(key))
        .collect();
    let jobs: Vec<(&'static str, &'static str, i32)> = if lazy_active {
        all_allowed.iter().copied().filter(|&(_, key, _)| is_eager_object_key(key)).collect()
    } else {
        all_allowed.clone()
    };
    let total = jobs.len();
    let deferred = all_allowed.len().saturating_sub(total);
    struct DirectJobOut {
        source: &'static str,
        key: &'static str,
        effect: Option<std::sync::Arc<ParticleEffect>>,
        lines: Vec<String>,
    }
    let slots: Vec<std::sync::Mutex<Option<DirectJobOut>>> = (0..total).map(|_| std::sync::Mutex::new(None)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(total).max(1);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                if d2r_assets::stop::requested() {
                    break;
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&(source, key, state)) = jobs.get(i) else { break };
                let (res, job_lines) = bind_one_direct_entry(
                    &session,
                    source,
                    key,
                    state,
                    lit,
                    omit_unported_env,
                    use_object_host,
                    &base_options,
                );
                *slots[i].lock().unwrap_or_else(|p| p.into_inner()) = Some(DirectJobOut {
                    source,
                    key,
                    effect: res.ok(),
                    lines: job_lines,
                });
            });
        }
    });
    let mut lines = Vec::new();
    let mut loaded = 0usize;
    let mut templates = 0usize;
    for slot in slots {
        if let Some(out) = slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
            lines.extend(out.lines);
            if let Some(e) = out.effect {
                templates += e.records.len();
                let cat_key = out.source.to_ascii_lowercase();
                if out.key == "1204forestaltar" {
                    cat.effects.insert(cat_key, e);
                } else {
                    cat.effects.entry(cat_key).or_insert(e);
                }
                loaded += 1;
            }
        }
    }
    if lazy_active {
        lines.push(format!(
            "clientportal object effects direct (lazy): prebound {loaded} of {total} eager programs ({templates} template records, {deferred} deferred on-demand) in {:.0} ms ({LAZY_BIND_ENV}=0: eager)",
            t0.elapsed().as_secs_f64() * 1000.0
        ));
    } else {
        lines.push(format!(
            "clientportal object effects direct: {loaded} of {total} programs bound ({templates} template records, 0 .pack files) in {:.0} ms ({DIRECT_PVM_ENV}=0: prepared .pack)",
            t0.elapsed().as_secs_f64() * 1000.0
        ));
    }
    lines
}

pub(crate) fn on_catalogue_cache_hit(root: &Path, lit: bool) {
    if !enabled() {
        return;
    }
    set_root(root);
    LAZY_LIT.store(lit, std::sync::atomic::Ordering::Relaxed);
    LAZY_FAILED.lock().unwrap_or_else(|p| p.into_inner()).clear();
}

/// Adds [`PROGRAMS`] to the start catalogue (scene HOOK, beside the camp programs). Returns the console lines.
///
/// the base entry `objfx[-lit]` is ensured here (converted when missing). The shrine entry
/// `objshrine[-lit]` loads only when it is cached; otherwise one background thread (castbg priority) converts
/// it while this start goes on without shrine effects, and the next start loads it. `D2R_SHRINE_FX=0`: no shrine
/// entry and no conversion.
pub fn extend_catalogue(cat: &mut Catalogue, root: &Path, lit: bool) -> Vec<String> {
    if !enabled() {
        return vec!["clientportal object effects off (D2R_OBJECT_FX=0)".into()];
    }
    set_root(root);
    if direct_pvm_on() {
        let lazy_active = lazy_bind_on() && std::env::var_os("D2R_OBJECT_FX_ONLY").is_none();
        return extend_catalogue_direct(cat, root, lit, lazy_active);
    }
    let base = ObjectFxPrep { lit, shrines: false };
    let (t0, released0) = (std::time::Instant::now(), crate::map_particles::RELEASED.load(std::sync::atomic::Ordering::Relaxed));
    let mut lines = Vec::new();
    let (mut loaded, mut total) = (0, 0);
    let cache = match prepared::Cache::from_env().map_err(|e| e.0).and_then(|c| c.ok_or_else(|| "preparation off (D2R_PREPARED=0)".to_string())) {
        Ok(c) => c,
        Err(e) => return vec![format!("clientportal object effects WITHHELD (prepared entry {}: {e})", base.kind())],
    };
    let source = prepared::source_or(vec![root.join(".local/extracted")]);
    match cache.ensure(&base, source.as_ref()) {
        Ok(entry) => load_entry(cat, &base, &entry, cache.dir(), &mut lines, &mut loaded, &mut total),
        Err(e) => lines.push(format!("clientportal object effects WITHHELD (prepared entry {}: {})", base.kind(), e.0)),
    }
    if shrines_enabled() {
        let shrines = ObjectFxPrep { lit, shrines: true };
        match cache.cached(&shrines, source.as_ref()) {
            Ok(Some(entry)) => load_entry(cat, &shrines, &entry, cache.dir(), &mut lines, &mut loaded, &mut total),
            Ok(None) => lines.push(convert_in_background(root, lit)),
            Err(e) => lines.push(format!("clientportal shrine effects WITHHELD (prepared entry {}: {})", shrines.kind(), e.0)),
        }
    }
    let released = crate::map_particles::RELEASED.load(std::sync::atomic::Ordering::Relaxed).saturating_sub(released0);
    lines.push(format!(
        "clientportal object effects: {loaded} of {total} programs loaded in {:.0} ms, recorded sample bodies released {:.1} MiB (read back from the prepared file on first use; {}=0 keeps them)",
        t0.elapsed().as_secs_f64() * 1000.,
        released as f64 / 1048576.,
        crate::map_particles::RELEASE_ENV
    ));
    lines
}

/// Bind all allowed server object and shrine programs eagerly via direct PVM without mutating env vars.
#[cfg(test)]
pub(crate) fn extend_catalogue_direct_eager(cat: &mut Catalogue, root: &Path, lit: bool) -> Vec<String> {
    set_root(root);
    extend_catalogue_direct(cat, root, lit, false)
}

/// Converts the shrine entry on one background thread per process (castbg priority). Its programs
/// are not added to this start's catalogue; the next start finds the entry cached. Returns the console line.
fn convert_in_background(root: &Path, lit: bool) -> String {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let kind = ObjectFxPrep { lit, shrines: true }.kind();
    if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return format!("clientportal shrine effects not loaded at this start (prepared entry {kind} is converting on a background thread)");
    }
    let root = root.to_path_buf();
    let spawned = crate::host_jobs::Builder::new().name("objshrine background".into()).spawn(move || {
        crate::map_particles::castbg::background_thread();
        let t = std::time::Instant::now();
        let prep = ObjectFxPrep { lit, shrines: true };
        let done = prepared::Cache::from_env().map_err(|e| e.0).and_then(|c| c.ok_or_else(|| "preparation off".to_string())).and_then(|c| {
            let source = prepared::source_or(vec![root.join(".local/extracted")]);
            c.ensure(&prep, source.as_ref()).map(|_| ()).map_err(|e| e.0)
        });
        match done {
            Ok(()) => {
                super::scene::clear_particle_catalogue_cache();
                println!("clientportal shrine effects: prepared entry {} converted in the background in {:.1} s; they load from the next start", prep.kind(), t.elapsed().as_secs_f32());
            }
            Err(e) => println!("clientportal shrine effects: background conversion of {} FAILED: {e}", prep.kind()),
        }
    });
    match spawned {
        Ok(_) => format!("clientportal shrine effects not loaded at this start: prepared entry {kind} missing, converting on a background thread (no wait; they load from the next start; D2R_SHRINE_FX=0 off)"),
        Err(e) => {
            if crate::host_jobs::closing() { STARTED.store(false, std::sync::atomic::Ordering::SeqCst); }
            format!("clientportal shrine effects WITHHELD (background conversion thread: {e})")
        }
    }
}

/// The renderer's verdict on an object program ([`super::camp::fx::refused_records`]) exports every
/// enabled recorded frame, so each join read every sample body of the object entries (about 0.6 GiB) and released
/// them right after. The verdict is a pure function of the prepared entry and of this executable's renderer, so the
/// programs found clean are noted in the cache folder (`.memo/objfx-clean-<entry output digest>.json`, valid for
/// this executable's size and time only); a noted program loads its record heads without the bodies
/// ([`ParticleEffect::load_heads`]) and skips the check. A new executable or entry checks once more.
/// The file keeps the notes of the last [`CleanMemo::EXES`] executables: with one note, two builds used in
/// turn on one cache (a test zip beside a development build) each replaced the other's and both checked at
/// every join (GPU result, series b51/b52: 711 MiB read again per join).
/// `D2R_OBJFX_MEMO=0`: every join checks, as before.
pub const MEMO_ENV: &str = "D2R_OBJFX_MEMO";
struct CleanMemo {
    path: Option<PathBuf>,
    exe: String,
    clean: std::collections::BTreeSet<String>,
    dirty: bool,
    /// The notes of other executables found in the file, oldest first (written back with this one's).
    others: Vec<Value>,
}
impl CleanMemo {
    /// Executables whose notes one file keeps.
    const EXES: usize = 4;
    fn exe_id() -> Option<String> {
        let m = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
        let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(format!("{}-{}", m.len(), t.as_nanos()))
    }
    fn open(cache: &Path, entry: &prepared::Entry) -> Self {
        Self::open_as(cache, entry, Self::exe_id())
    }
    fn open_as(cache: &Path, entry: &prepared::Entry, exe: Option<String>) -> Self {
        let off = std::env::var(MEMO_ENV).is_ok_and(|v| v.trim() == "0") || std::env::var(crate::map_particles::RELEASE_ENV).is_ok_and(|v| v == "0");
        let (Some(exe), false) = (exe, off) else {
            return Self { path: None, exe: String::new(), clean: Default::default(), dirty: false, others: Vec::new() };
        };
        let path = cache.join(".memo").join(format!("objfx-clean-{}.json", entry.digest()));
        let noted: Option<Value> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        // {"exes": [{"exe", "clean"}, ...]}, oldest first; a file of one executable ({"exe", "clean"}) is read too.
        let notes: Vec<Value> = match noted {
            Some(v) if v["exes"].is_array() => v["exes"].as_array().cloned().unwrap_or_default(),
            Some(v) if v["exe"].is_string() => vec![v],
            _ => Vec::new(),
        };
        let (mine, others): (Vec<Value>, Vec<Value>) = notes.into_iter().filter(|v| v["exe"].is_string() && v["clean"].is_array()).partition(|v| v["exe"].as_str() == Some(exe.as_str()));
        let clean = mine.last().and_then(|v| v["clean"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect())).unwrap_or_default();
        Self { path: Some(path), exe, clean, dirty: false, others }
    }
    fn knows(&self, bundle: &str) -> bool {
        self.path.is_some() && self.clean.contains(bundle)
    }
    fn note(&mut self, bundle: &str) {
        if self.path.is_some() && self.clean.insert(bundle.to_string()) {
            self.dirty = true;
        }
    }
    /// Best effort (a note that cannot be written costs the next join one more check).
    fn store(&self) {
        let Some(path) = self.path.as_ref().filter(|_| self.dirty) else { return };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut exes: Vec<Value> = self.others.iter().skip((self.others.len() + 1).saturating_sub(Self::EXES)).cloned().collect();
        exes.push(json!({"exe": self.exe, "clean": self.clean}));
        let body = json!({"exes": exes});
        let done = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&tmp, body.to_string())).and_then(|_| std::fs::rename(&tmp, path));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Loads the programs of one prepared object entry into the catalogue (report order), adding console lines.
fn load_entry(cat: &mut Catalogue, prep: &ObjectFxPrep, entry: &prepared::Entry, cache: &Path, lines: &mut Vec<String>, loaded: &mut usize, total: &mut usize) {
    let mut memo = CleanMemo::open(cache, entry);
    let mut heads = 0;
    let report: Vec<Value> = match std::fs::read(entry.dir.join(REPORT)).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
        Ok(r) => r,
        Err(e) => {
            lines.push(format!("clientportal object effects WITHHELD ({} report: {e})", prep.kind()));
            return;
        }
    };
    *total += report.len();
    for r in &report {
        let (key, source) = (r["key"].as_str().unwrap_or(""), r["source"].as_str().unwrap_or(""));
        let name = source.rsplit('/').next().unwrap_or(source);
        if (key.ends_with("portal_h") && !red_portals_enabled())
            || (key.starts_with("1319") && !shrines_enabled())
            || (key == "1204forestaltar" && !forest_altar_fx_enabled())
            || !only(key)
        {
            continue;
        }
        if let Some(why) = r["refused"].as_str() {
            if is_light_only_object_fx(source) {
                lines.push(format!("clientportal object effect {name} light-only: no particle bundle (pack: {why}); its GeometryLight layers are admitted by object_lights"));
            } else {
                lines.push(format!("clientportal object effect {name} WITHHELD (pack: {why})"));
            }
            continue;
        }
        if let Some(why) = r["lit_refused"].as_str() {
            lines.push(format!("clientportal object effect {name} packed UNLIT ({why})"));
        }
        if let Some(why) = r["host1319h"].as_str() {
            lines.push(format!("clientportal object effect {name} packed under the round 1319h host: {why}"));
        }
        let bundle_name = r["bundle"].as_str().map_or(format!("fx-{key}"), str::to_string);
        let bundle = entry.dir.join("bundles").join(&bundle_name);
        // A program noted clean for this entry and executable loads without its sample bodies.
        let known = memo.knows(&bundle_name);
        let got = if known { ParticleEffect::load_heads(source, &bundle, &entry.dir) } else { ParticleEffect::load(source, &bundle, &entry.dir) };
        match got {
            Ok(e) => {
                let refused = if known { Vec::new() } else { super::camp::fx::refused_records(&e, &bundle) };
                if !refused.is_empty() {
                    lines.push(format!("clientportal object effect {name} WITHHELD (records {} refused by the renderer)", refused.join(", ")));
                    continue;
                }
                if known {
                    heads += 1;
                } else {
                    memo.note(&bundle_name);
                }
                lines.push(format!("clientportal object effect {name} loaded ({} records, prepared {})", e.records.len(), prep.kind()));
                let cat_key = source.to_ascii_lowercase();
                if key == "1204forestaltar" {
                    // Replace any legacy single-state unlit BUNDLES forest_altar entry with the
                    // multi-state (Neutral/Operating/Opened) pack.
                    cat.effects.insert(cat_key, release(e));
                } else {
                    cat.effects.entry(cat_key).or_insert(release(e));
                }
                *loaded += 1;
            }
            Err(e) => lines.push(format!("clientportal object effect {name} WITHHELD (bundle load: {e})")),
        }
    }
    memo.store();
    lines.push(format!(
        "clientportal object effects loadperf: {heads} programs of {} loaded without their sample bodies (noted clean by an earlier start of this executable; {} more noted now; {MEMO_ENV}=0: the renderer check and the bodies at every start)",
        prep.kind(),
        if memo.dirty { memo.clean.len().saturating_sub(heads) } else { 0 }
    ));
}

/// the shrine programs make the object catalogue about 0.5 GiB of recorded samples (mostly
/// mesh-preview.d12), of which a level shows a few. As start does for cast and buff bundles, each record drops
/// its sample bodies after load ([`crate::map_particles::ParticleRecord::release_samples`]);
/// `ParticleFrameStore::frame` reads them back from the immutable prepared file on first use. `D2R_RELEASE_SAMPLES=0`
/// keeps them.
fn release(e: std::sync::Arc<ParticleEffect>) -> std::sync::Arc<ParticleEffect> {
    if std::env::var(crate::map_particles::RELEASE_ENV).is_ok_and(|v| v == "0") {
        return e;
    }
    match std::sync::Arc::try_unwrap(e) {
        Ok(mut e) => {
            for r in &mut e.records {
                if let Some(r) = std::sync::Arc::get_mut(r) {
                    r.release_samples();
                }
            }
            std::sync::Arc::new(e)
        }
        Err(e) => e,
    }
}

fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let (u, w) = ([q[0], q[1], q[2]], q[3]);
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let t = cross(u, v).map(|x| 2.0 * x);
    let c = cross(u, t);
    [v[0] + w * t[0] + c[0], v[1] + w * t[1] + c[1], v[2] + w * t[2] + c[2]]
}

/// The placement matrix carries the definition's root `rotationOverride`, as the model
/// parts under the same unit root do (`object_pick::root_world`) and as map-placed effects carry their composed
/// entity transform (d2r-map `map_vfx`, `chain_world`). CPU probe `candles`: `vfx_holy_shrine_act_1` writes
/// the same particle positions under owner rotation 45 degrees and identity, so the owner rotation alone left its
/// candle flames unrotated beside the 45-degree model. `D2R_OBJECT_FX_ROOT_ROTATION=0`: translation only (the
/// former camp rule).
pub fn root_rotation_on() -> bool {
    std::env::var("D2R_OBJECT_FX_ROOT_ROTATION").map_or(true, |v| v.trim() != "0")
}

/// Town Portal and Red Portal appeared partly below ground. Check for double rotation.
/// `vfx_town_portal_NewStuff.particles` / `NewRed` / `RedVersion` read `owner_q` (`+45 deg Y`) inside the
/// PopcornFX VM to rotate `[0, 4.026, +3.0]` -> `[+2.121, 4.026, +2.121]` and orient the portal oval toward
/// the isometric camera. Applying `+45 deg Y` a second time in `p.world` double-rotated portals to `+90 deg Y`.
/// Additionally, the portal oval meshes (`fx_mesh_portalSphere_01`, `innerflow_3`, `convex_long_hole_vertexalpha`)
/// have local half-heights 3.46..4.88 scaled by 1.14..1.59 at `pos.y = 4.026`, clipping `-0.55..-1.58..-3.72` HD
/// below the floor at `y = 0`. Lifting portal VFX root Y by `PORTAL_GROUND_LIFT_HD` (`+2.2` HD) floats the
/// portal oval cleanly above the ground plane without clipping.
/// Off switches: `D2R_PORTAL_GROUND_LIFT=0` and `D2R_PORTAL_NO_DOUBLE_ROT=0`.
pub const PORTAL_GROUND_LIFT_HD: f64 = 2.2;

pub fn portal_ground_lift_on() -> bool {
    std::env::var_os("D2R_PORTAL_GROUND_LIFT").is_none_or(|v| v != "0")
}

pub fn portal_no_double_rot_on() -> bool {
    std::env::var_os("D2R_PORTAL_NO_DOUBLE_ROT").is_none_or(|v| v != "0")
}

/// The placements of one object at plan-local HD ground `hd` and height `y` (the camp rule; the matrix carries
/// the root rotation `q`, [`root_rotation_on`]).
pub fn placements(key: u64, definition: &str, q: [f64; 4], vfx: &[Vfx], hd: [f32; 2], y: f32) -> Vec<VfxPlacement> {
    let q = if crate::object_pick::object_root_rule_on() {
        q
    } else {
        crate::object_pick::applied_root_rotation(definition, q.map(|v| v as f32)).map(f64::from)
    };
    placements_with(key, definition, q, vfx, hd, y, root_rotation_on())
}

fn placements_with(key: u64, definition: &str, q: [f64; 4], vfx: &[Vfx], hd: [f32; 2], y: f32, rotated: bool) -> Vec<VfxPlacement> {
    let lift_on = portal_ground_lift_on();
    let no_double_rot = portal_no_double_rot_on();
    vfx.iter()
        .enumerate()
        .map(|(n, v)| {
            let portal = is_portal_vfx(&v.filename);
            let rot_world = rotated && !(portal && no_double_rot);
            let axis = |i: usize| {
                let mut e = [0.; 3];
                e[i] = 1.;
                let c = if rot_world { rotate(q, e) } else { e };
                [c[0], c[1], c[2], 0.]
            };
            let off = rotate(q, v.local);
            let y_lift = if portal && lift_on { PORTAL_GROUND_LIFT_HD } else { 0.0 };
            let (x, y, z) = (f64::from(hd[0]) + off[0], f64::from(y) + off[1] + y_lift, f64::from(hd[1]) + off[2]);
            let window: WindowKey = (((x / 160.).floor() * 16.) as i32, ((z / 160.).floor() * 16.) as i32);
            VfxPlacement {
                window,
                entity: format!("objfx {key:#x}/{}", v.entity),
                id: DYN_ID | (key & 0x00FF_FFFF_FFFF_FFFF) << 4 | n as u64 & 0xF,
                source: format!("server object {key:#x} ({definition})"),
                filename: v.filename.clone(),
                hard_kill_on_destroy: v.hard_kill,
                world: [axis(0), axis(1), axis(2), [x, y, z, 1.]],
            }
        })
        .collect()
}

/// Light-only server object VFX programs (GeometryLight renderers only; no mesh/billboard bundle).
/// Simulated per placed server object with live `__a_ObjectState` updates and admitted via `object_lights`.
const LIGHT_ONLY_OBJECT_FX: [&str; 1] = [
    "data/hd/vfx/particles/objects/env_stone/stone_alpha/vfx_glow_light.particles",
];

fn is_light_only_object_fx(filename: &str) -> bool {
    let norm = filename.replace('\\', "/").to_ascii_lowercase();
    LIGHT_ONLY_OBJECT_FX.iter().any(|p| *p == norm)
}

/// Update the current local hero position in plan-local HD coordinates for player-anchored quest bursts.
pub fn set_hero_ground(ground_hd: [f32; 2]) {
    with(|s| s.hero_ground_hd = Some(ground_hd));
}

/// Trigger `S2C 0x89` event 0 (`DenOfEvilLightReset`, `missiles.txt` 287 `denofevillight` ->
/// `light_beams.json` `FX_light_beams_missiles.particles`, Range 300 = 12 s) at the local hero.
/// Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_den_of_evil_light() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const ITEMS: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/missiles/light_beams/FX_light_beams_missiles.particles",
        local: [0., 0., 0.],
    }];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "den_of_evil_light",
            anchor_substr: "",
            anchor_pos: None,
            use_hero_anchor: true,
            items: ITEMS,
            delay_s: 0.0,
            duration_s: 12.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A1_1204_0000_0001,
        });
    });
}

/// Trigger `S2C 0x89` event 3 (`PlaceHoradricStaff`, `missiles.txt` 338 `horadricstaff` + 339 `horadriclightning`)
/// at the supplied `seven_tombs_receptacle` orifice. Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_horadric_staff() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const STAFF: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/missiles/horadric_staff/fx_horadric_staff.particles",
        local: [0., 0., 0.],
    }];
    const LIGHTNING: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/missiles/lightning_strike/LightningStrike.particles",
        local: [0., 3.0, 0.], // lightning_strike.json TransformDefinitionComponent position.y = 3.0
    }];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "horadric_staff",
            anchor_substr: "seven_tombs_receptacle",
            anchor_pos: None,
            use_hero_anchor: false,
            items: STAFF,
            delay_s: 0.0,
            // Installed `missiles.txt` 338 `horadricstaff` Range = 440 frames at 25 Hz (17.6 s),
            // spanning through the server tomb wall opening (`(440 - 75) / 20` quest ticks ~ 14.4-15.2 s).
            duration_s: 17.6,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A2_1204_0000_0001,
        });
        s.quest_bursts.push(QuestBurst {
            tag: "horadric_staff_lightning",
            anchor_substr: "seven_tombs_receptacle",
            anchor_pos: None,
            use_hero_anchor: false,
            items: LIGHTNING,
            // Classic `ProcessHoradricStaff` fires `horadriclightning` at frame 165 remaining (`(440 - 165) * 40 ms = 11.0 s`).
            delay_s: 11.0,
            duration_s: 4.5,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A2_1204_0000_0003,
        });
    });
}

/// Trigger `S2C 0x89` event 14 (`HoradricForge`, `missiles.txt` 373 `hfcontrol` -> 374..376 `hffragment1..3`
/// `vfx_soul_forge_shard.particles` + 377 `hfspirit1` `soul_forge_rising_soul.particles`) at the supplied
/// `soul_stone_forge` Hellforge anvil. Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_hellforge_smash() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const SHARDS: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/missiles/soul_forge_shard/vfx_soul_forge_shard.particles",
        local: [0., 0.25, 0.], // soul_forge_shard.json TransformDefinitionComponent position.y = 0.25
    }];
    const SOUL: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/missiles/soul_forge_rising_soul/soul_forge_rising_soul.particles",
        local: [0., 0., 0.],
    }];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "hellforge_shards",
            anchor_substr: "soul_stone_forge",
            anchor_pos: None,
            use_hero_anchor: false,
            items: SHARDS,
            delay_s: 0.0,
            duration_s: 4.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A4_1204_0000_0001,
        });
        for (i, delay_s) in [0.8_f64, 1.8, 2.8].into_iter().enumerate() {
            s.quest_bursts.push(QuestBurst {
                tag: "hellforge_soul",
                anchor_substr: "soul_stone_forge",
                anchor_pos: None,
                use_hero_anchor: false,
                items: SOUL,
                delay_s,
                duration_s: 5.0,
                armed_at: None,
                started: None,
                serials: Vec::new(),
                key_seed: 0x00A4_1204_0000_0010 + i as u64,
            });
        }
    });
}

/// Trigger `S2C 0x89` event 6 (`RestoreTaintedSun`, `taintedsuncontrol` / `taintedsunflash` /
/// `taintedsunball`) at the supplied `tainted_sun_shrine` altar. Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_tainted_sun() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const ITEMS: &[QuestBurstItem] = &[
        QuestBurstItem {
            file: "data/hd/vfx/particles/missiles/yellow_ball_glow_intro/vfx_yellowBall_glow_light.particles",
            local: [0., 0., 0.],
        },
        QuestBurstItem {
            file: "data/hd/vfx/particles/missiles/yellow_ball_glow_intro/vfx_yellowBall_glow_intro.particles",
            local: [0., 3.0, 0.], // yellow_ball_glow_intro.json TransformDefinitionComponent position.y = 3.0
        },
        QuestBurstItem {
            file: "data/hd/vfx/particles/missiles/yellow_ball_glow_2/vfx_yellowBall_glow_2.particles",
            local: [0., 3.0, 0.], // yellow_ball_glow_2.json TransformDefinitionComponent position.y = 3.0
        },
    ];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "tainted_sun",
            anchor_substr: "tainted_sun_shrine",
            anchor_pos: None,
            use_hero_anchor: false,
            items: ITEMS,
            delay_s: 0.0,
            duration_s: 6.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A2_1204_0000_0006,
        });
    });
}

/// Trigger `S2C 0x89` event 16 (`FreeAnya`, `missiles.txt` 528 `anya center` -> 532 `anya icemagic`
/// `vfx_expansion_icecavequest_magic.particles` + 597 `anyasteam1` `vfx_anyasteam_1.particles`, plus
/// `anya_yet_again_opened` `fx_anya_yet_again_burst.particles` at 1.533 s) at the supplied `anya_yet_again`
/// ice prison. Captures the ice prison position immediately because the server removes it shortly after opening.
/// Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_free_anya() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const ITEMS: &[QuestBurstItem] = &[
        QuestBurstItem {
            file: "data/hd/vfx/particles/missiles/expansion_icecavequest_magic/vfx_expansion_icecavequest_magic.particles",
            local: [0., 0., 0.],
        },
        QuestBurstItem {
            file: "data/hd/vfx/particles/missiles/anyasteam_1/vfx_anyasteam_1.particles",
            local: [0., 0., 0.],
        },
    ];
    const BURST: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_burst.particles",
        local: [0., 0., 0.],
    }];
    with(|s| {
        let cached_pos = s
            .supplied
            .values()
            .find(|sup| sup.definition.to_ascii_lowercase().contains("anya_yet_again"))
            .map(|sup| sup.ground_hd);
        s.quest_bursts.push(QuestBurst {
            tag: "free_anya",
            anchor_substr: "anya_yet_again",
            anchor_pos: cached_pos,
            use_hero_anchor: true,
            items: ITEMS,
            delay_s: 0.0,
            duration_s: 8.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A5_1204_0000_0010,
        });
        s.quest_bursts.push(QuestBurst {
            tag: "free_anya_burst",
            anchor_substr: "anya_yet_again",
            anchor_pos: cached_pos,
            use_hero_anchor: true,
            items: BURST,
            delay_s: 1.533,
            duration_s: 5.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A5_0000_0000_0011,
        });
    });
}

/// Trigger Arreat Summit Ancients core burst (`missiles.txt` 541 `ancient death center` ->
/// `ancient_death_center.json` `vfx_ancientbarb_ancientCore.particles`) anchored strictly on the
/// supplied `ancients_altar` (never on the hero in Worldstone Chamber). Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_worldstone_shake() {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const ITEMS: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/character/enemy/ancientbarb1/vfx_ancientbarb_ancientCore.particles",
        local: [0., 0., 0.],
    }];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "worldstone_shake",
            anchor_substr: "ancients_altar",
            anchor_pos: None,
            use_hero_anchor: false,
            items: ITEMS,
            delay_s: 0.0,
            duration_s: 10.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A5_1204_0000_0013,
        });
    });
}

/// Trigger Radament death `radamenthandofgod` (`HandofGodMissile.particles`)
/// at the given plan HD position. Off switch: `D2R_QUEST_BURST=0`.
pub fn trigger_radament_death(ground_hd: [f32; 2]) {
    if std::env::var("D2R_QUEST_BURST").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    const ITEMS: &[QuestBurstItem] = &[QuestBurstItem {
        file: "data/hd/vfx/particles/overlays/common/handofgod/HandofGodMissile.particles",
        local: [0., 0., 0.],
    }];
    with(|s| {
        s.quest_bursts.push(QuestBurst {
            tag: "radament_death",
            anchor_substr: "",
            anchor_pos: Some(ground_hd),
            use_hero_anchor: false,
            items: ITEMS,
            delay_s: 0.0,
            duration_s: 5.0,
            armed_at: None,
            started: None,
            serials: Vec::new(),
            key_seed: 0x00A2_1204_0000_0002,
        });
    });
}

/// Cairn Stones activation reference (0:00-0:52): arm the `missiles.txt` row 288
/// (`cairnstones`) lightning storm (`lightning_bolt_big_cairn.particles` + `lightning_cairn.particles`) centered
/// on the supplied Cairn Stones (`stone_alpha..stone_lambda`). Off switch: `D2R_CAIRN_STORM=0`.
pub fn trigger_cairn_stones_portal() {
    if std::env::var("D2R_CAIRN_STORM").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    with(|s| {
        s.cairn_storm = Some(CairnStorm {
            started: None,
            next_bolt: 0.0,
            next_pillar: 0.0,
            warmed: false,
            seq: 0,
            live_bolts: Vec::new(),
        });
    });
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R: Default>(f: impl FnOnce(&mut State) -> R) -> R {
    if let Some(world) = crate::host_jobs::world_objects() {
        return world.visit(f);
    }
    legacy(f)
}
fn legacy<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn set_root(root: &Path) {
    with(|s| s.root = Some(root.to_path_buf()));
}

/// A server object (`Some((definition, plan-local HD ground))`) or its removal.
pub fn supply(key: u64, object: Option<(&str, [f32; 2])>) {
    with(|s| match object {
        Some((definition, ground_hd)) => {
            s.supplied.insert(key, Supplied { definition: definition.into(), ground_hd });
        }
        None => {
            s.supplied.remove(&key);
            s.modes.remove(&key);
            s.shrines.remove(&key);
            s.waiting.remove(&key);
        }
    });
    if object.is_none() {
        crate::object_pick::actors::door_anim::forget(key); // round 1319
    }
}

/// The live mode of server object `key` (0x51, 0x0E, the client's operate step).
pub fn set_mode(key: u64, mode: u8) {
    legacy(|s| {
        s.modes.insert(key, mode);
    });
    crate::object_pick::actors::door_anim::set_mode(key, mode); // the door clip hosts
}

/// The shrines.txt code of shrine object `key` (0x51 interact type).
pub fn set_shrine(key: u64, code: u8) {
    legacy(|s| {
        s.shrines.insert(key, code);
    });
}

/// Retail reference for shrine lighting (horn shrine candles). The `GeometryLight` layers of the
/// server-object effects become map point lights, like the camp fires (`camp::fire_lights`) and the casts
/// (`cast_lights`): the shared particle light reader (`light_samples`) and admission (`admit`), labels
/// `objfx light #serial`, replaced every frame. Before this, an object program's light layer (the holy shrine's
/// Operating `light`, a shrine's fire light) drew nothing. Admission to the grid with `Light.IncludeInLightGrid = 0`
/// is the same HYPOTHESIS as for the camp fires. `D2R_OBJECT_FX_LIGHTS=0`: off.
pub fn object_lights_on() -> bool {
    std::env::var("D2R_OBJECT_FX_LIGHTS").map_or(true, |v| v.trim() != "0")
}

/// Once per frame, after the streamer sync (scene HOOK). Returns the admitted point count; says each program's state
/// event routes and light layers once (`objfx program ...`): the log shows which object state starts which layer
/// on the installed game version.
pub fn object_lights(s: &mut ParticleStreamer, sources: &mut crate::map_lights::MapLightSources, now: f64, camp_on: bool) -> usize {
    object_lights_culled(s, sources, now, camp_on, None)
}

/// [`object_lights`] with optional view-frustum culling (`view * projection`)
/// so off-screen dynamic object lights skip PVM ticks (`D2R_LIGHT_CULL_FAST=0` off).
pub fn object_lights_culled(
    s: &mut ParticleStreamer,
    sources: &mut crate::map_lights::MapLightSources,
    now: f64,
    camp_on: bool,
    clip: Option<&[f32; 16]>,
) -> usize {
    use crate::map_particle_lights::{admit, cached_renderers, light_samples};
    sources.points.retain(|l| !l.label.starts_with("objfx light "));
    if !object_lights_on() {
        return 0;
    }
    let Some(n) = s.native.as_mut() else { return 0 };
    let cull_clip = clip.filter(|_| super::camp::light_cull_fast_on());
    // Advance visible dynamic object light sims in parallel (`D2R_FIRE_LIGHTS_PARALLEL=0`: serial).
    static PAR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *PAR.get_or_init(|| std::env::var("D2R_FIRE_LIGHTS_PARALLEL").map_or(true, |v| v.trim() != "0")) {
        let mut targets: std::collections::BTreeMap<u64, usize> = std::collections::BTreeMap::new();
        for (serial, inst) in &s.instances {
            if inst.entity_id & 0xF000_0000_0000_0000 != DYN_ID || (camp_on && super::camp::camp_fire_program(&inst.key)) {
                continue;
            }
            if let Some(c) = cull_clip
                && !super::camp::light_in_view([inst.world[12], inst.world[13], inst.world[14]], super::camp::LIGHT_CULL_RADIUS, c)
            {
                continue;
            }
            if n.effects.get(&inst.key).and_then(|e| cached_renderers(&inst.key, e)).is_some_and(|r| !r.is_empty()) {
                targets.insert(*serial, crate::map_particles::placement_frame(now, inst.spawned));
            }
        }
        let par_min = if cull_clip.is_some() { 2 } else { crate::map_particles::native_particles::ADVANCE_PARALLEL_FROM };
        if targets.len() >= par_min {
            n.advance_all(&targets);
        }
    }
    let mut admitted = 0;
    let mut said = Vec::new();
    for (serial, inst) in &s.instances {
        // Camp fire programs keep their one admission (camp::fire_lights admits by program key) when the camp
        // path is on; without a camp anchor it is off, and this path admits them.
        if inst.entity_id & 0xF000_0000_0000_0000 != DYN_ID || (camp_on && super::camp::camp_fire_program(&inst.key)) {
            continue;
        }
        if let Some(c) = cull_clip
            && !super::camp::light_in_view([inst.world[12], inst.world[13], inst.world[14]], super::camp::LIGHT_CULL_RADIUS, c)
        {
            continue;
        }
        let renderers = {
            let Some(e) = n.effects.get(&inst.key) else { continue };
            let renderers = cached_renderers(&inst.key, e);
            if with(|st| st.said.insert(format!("objfx program {}", inst.key))) {
                // Each routed layer with its renderer classes (0 billboard, 2 mesh, 5 light, ...).
                let route = |ch: &str| {
                    e.program.routes.iter().filter(|r| r.channel == ch)
                        .map(|r| (r.target, e.program.layers.get(r.target as usize).map(|l| l.renderers.iter().map(|x| x.class).collect::<Vec<_>>()).unwrap_or_default()))
                        .collect::<Vec<_>>()
                };
                said.push(format!(
                    "objfx program {} ({} layers): __e_Neutral -> (layer, renderer classes) {:?}, __e_Operating -> {:?}, __e_Operated -> {:?}; GeometryLight layers {:?}",
                    inst.key.rsplit('/').next().unwrap_or(&inst.key), e.program.layers.len(), route("__e_Neutral"), route("__e_Operating"), route("__e_Operated"),
                    renderers.as_ref().map(|r| r.iter().map(|x| x.layer).collect::<Vec<_>>())
                ));
            }
            match renderers {
                Some(r) if !r.is_empty() => r,
                _ => continue,
            }
        };
        n.advance(*serial, crate::map_particles::placement_frame(now, inst.spawned));
        let Some(sim) = n.sims.get(serial) else { continue };
        let Some(e) = n.effects.get(&inst.key) else { continue };
        let samples = light_samples(&sim.inst, &e.plans, &renderers, &inst.world);
        let (lit, over, _) = admit(sources, &format!("objfx light #{serial}"), &samples);
        if lit > 0 && with(|st| st.said.insert(format!("objfx lit {}", inst.key))) {
            said.push(format!("objfx light {}: first admitted {lit} point light(s), {over} over the grid cap (frame-local; D2R_OBJECT_FX_LIGHTS=0 off)",
                inst.key.rsplit('/').next().unwrap_or(&inst.key)));
        }
        admitted += lit;
    }
    admitted += light_only_object_lights(n, sources, now, &mut said);
    for l in said {
        println!("{l}");
    }
    admitted
}

/// A floor wait of an object's effects is said from this length on (seconds; log threshold only).
const WAIT_SAID_S: f64 = 0.25;

/// Simulate light-only server object programs (e.g. Cairn Stones `vfx_glow_light.particles`) with their
/// live `__a_ObjectState` and admit their `GeometryLight` layers to the map light grid.
fn light_only_object_lights(
    n: &crate::map_particles::native_particles::NativeSet,
    sources: &mut crate::map_lights::MapLightSources,
    now: f64,
    said: &mut Vec<String>,
) -> usize {
    use crate::map_particle_lights::{admit, light_renderers, light_samples};
    with(|st| {
        if st.light_only_sims.is_empty() {
            return 0;
        }
        let needed: std::collections::BTreeSet<String> = st
            .light_only_sims
            .values()
            .flatten()
            .map(|l| l.filename.replace('\\', "/").to_ascii_lowercase())
            .collect();
        for key in needed {
            if st.light_only_programs.contains_key(&key) {
                continue;
            }
            let bound = (|| -> Result<LightOnlyProgram, String> {
                let bytes = d2r_assets::gamefiles::read_under(&n.cfg.extracted, &key).map_err(|e| format!("{key}: {e}"))?;
                let program = std::sync::Arc::new(d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| format!("bind: {e:?}"))?);
                let plans = d2r_particles::pvm::capture::plan(&program).map_err(|e| format!("capture plan: {e:?}"))?;
                let renderers = light_renderers(&program, &plans)?;
                if renderers.is_empty() {
                    return Err("no GeometryLight renderer".into());
                }
                Ok((program, plans, renderers))
            })();
            let name = key.rsplit('/').next().unwrap_or(&key);
            let entry = match bound {
                Ok(b) => {
                    if st.said.insert(format!("objfx lightonly bind {key}")) {
                        said.push(format!("objfx light-only program {name}: {} layers, {} GeometryLight renderers", b.0.layers.len(), b.2.len()));
                    }
                    Some(std::sync::Arc::new(b))
                }
                Err(e) => {
                    if st.said.insert(format!("objfx lightonly bind err {key}")) {
                        said.push(format!("objfx light-only program {name} WITHHELD ({e})"));
                    }
                    None
                }
            };
            st.light_only_programs.insert(key, entry);
        }
        let (slot_rule, camera, catch_up) = (n.cfg.slot_rule, n.cfg.camera, n.cfg.catch_up);
        let mut admitted_total = 0;
        for (&obj_key, list) in &mut st.light_only_sims {
            for (idx, l) in list.iter_mut().enumerate() {
                let norm = l.filename.replace('\\', "/").to_ascii_lowercase();
                let Some(Some(prog)) = st.light_only_programs.get(&norm) else { continue };
                if l.sim.is_none() {
                    let cfg = d2r_particles::pvm::InstanceConfig {
                        seed: d2r_particles::pvm::SeedPolicy::Native { root_word: (obj_key as u32).wrapping_add(idx as u32) },
                        slot_rule,
                        effect_id: l.effect_id,
                        owner_q: Some(l.owner_q),
                        owner_velocity: [0.0; 3],
                        object_state: Some(l.mode as i32),
                        camera_position: camera,
                        color_variant: None,
                        allow_reference_stubs: false,
                        missile_frames: None,
                        native_axes: true,
                        ..Default::default()
                    };
                    let created = match d2r_particles::pvm::EffectInstance::new(prog.0.clone(), cfg.clone()) {
                        Err(e) if object_host_enabled() && (e.0.contains("new_host") || e.0.contains("need allow_reference_stubs") || e.0.contains("dxformdt_l2w")) => {
                            let cfg = d2r_particles::pvm::InstanceConfig { allow_reference_stubs: true, ..cfg };
                            crate::map_particles::cast::new_instance(prog.0.clone(), cfg)
                        }
                        other => other,
                    };
                    match created {
                        Ok(inst) => l.sim = Some((inst, now)),
                        Err(e) => {
                            if st.said.insert(format!("objfx lightonly inst err {norm}")) {
                                said.push(format!("objfx light-only program {norm} WITHHELD (instance: {})", e.0));
                            }
                            continue;
                        }
                    }
                }
                let Some((inst, born)) = l.sim.as_mut() else { continue };
                inst.cfg.object_state = Some(l.mode as i32);
                let target = crate::map_particles::placement_frame(now, *born) as u64 + 1;
                let mut stepped = 0;
                while inst.frame < target && stepped < catch_up {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        if st.said.insert(format!("objfx lightonly tick err {norm}")) {
                            said.push(format!("objfx light-only program {norm} WITHHELD (tick: {})", e.0));
                        }
                        break;
                    }
                    stepped += 1;
                }
                let samples = light_samples(inst, &prog.1, &prog.2, &l.world);
                let (lit, over, _) = admit(sources, &format!("objfx light lightonly #{obj_key:#x}-{idx}"), &samples);
                if lit > 0 && st.said.insert(format!("objfx lightonly lit {norm}")) {
                    said.push(format!("objfx light-only {}: first admitted {lit} point light(s), {over} over cap", norm.rsplit('/').next().unwrap_or(&norm)));
                }
                admitted_total += lit;
            }
        }
        admitted_total
    })
}

fn use_chronicle_portal(definition: &str, key: u64, available: bool, inputs: Option<&super::object_state::Inputs>) -> bool {
    available && definition.eq_ignore_ascii_case(TOWN_PORTAL) && inputs.is_some_and(|inputs| inputs.chronicle_portal(key))
}

fn select_portal_program(p: &mut VfxPlacement, chronicle: bool) {
    // Change only this instance. The parsed definition is shared by all owners.
    if chronicle && p.filename.eq_ignore_ascii_case(BASE_PORTAL_FX) {
        p.filename = CHRONICLE_PORTAL_FX.into();
    }
}

// A cosmetic change keeps the portal's placement clock. Limit replay to one
// native advance so an old portal cannot accumulate a simulation backlog.
// NativeSim advances through the target frame inclusively, starting at zero.
fn portal_switch_start(now: f64, spawned: f64, catch_up: usize) -> f64 {
    let earliest = now - catch_up.saturating_sub(1) as f64 / 60.;
    spawned.max(earliest).min(now)
}

/// client HOOK, once per frame before `Scene::frame`: spawn, move or despawn the effect instances of the
/// supplied objects. `bound`: objects the camp path draws (skipped). `ground`: floor height at plan-local HD x z.
/// Returns console lines (each said once).
pub fn frame(streamer: &mut ParticleStreamer, bound: &dyn Fn(u64) -> bool, ground: &dyn Fn(f32, f32) -> Option<f32>, now: f64) -> Vec<String> {
    if !enabled() {
        return Vec::new();
    }
    let world = crate::host_jobs::world_objects();
    with(|s| {
        let mut lines = Vec::new();
        let available = streamer.catalogue.effects.contains_key(CHRONICLE_PORTAL_FX);
        let inputs = world.as_ref().map(|w| w.inputs.as_ref());
        let chronicle = |key, sup: &Supplied| use_chronicle_portal(&sup.definition, key, available, inputs);
        let mut portal_clocks = BTreeMap::new();
        // Gone, moved, changed variant, or lost with a rebuilt streamer: respawn below if still supplied.
        let keys: Vec<u64> = s.spawned.keys().copied().collect();
        for key in keys {
            let (previous, serials, previous_mode) = &s.spawned[&key];
            let keep = s.supplied.get(&key).is_some_and(|sup| {
                if previous != sup || !serials.iter().all(|&serial| streamer.resident(serial)) {
                    return false;
                }
                let was_special = s.spawned_chronicle_portals.contains(&key);
                if chronicle(key, sup) == was_special {
                    return true;
                }
                let old_program = if was_special { CHRONICLE_PORTAL_FX } else { BASE_PORTAL_FX };
                if let Some(native) = &streamer.native
                    && let Some(old) = serials.iter().filter_map(|id| streamer.instances.get(id))
                        .find(|i| i.key == old_program && native.sims.contains_key(&i.serial))
                {
                    portal_clocks.insert(key, (*previous_mode, portal_switch_start(now, old.spawned, native.cfg.catch_up)));
                }
                false
            });
            if !keep {
                s.spawned_chronicle_portals.remove(&key);
                let serials = s.spawned.remove(&key).map(|e| e.1).unwrap_or_default();
                for serial in serials {
                    streamer.despawn_dynamic(serial);
                }
                s.light_only_sims.remove(&key);
            }
        }
        let root = s.root.clone();
        icons(s, streamer, &world, root.as_deref(), ground, now, &mut lines);
        cairn_storm_frame(s, streamer, ground, now, &mut lines);
        quest_bursts_frame(s, streamer, ground, now, &mut lines);
        for (&key, sup) in &s.supplied {
            let mode = u32::from(match &world {
                Some(world) => world.inputs.mode(key).map(|row| row.0),
                None => s.modes.get(&key).copied(),
            }.unwrap_or(0));
            let is_bound = bound(key);
            if let Some((_, serials, state)) = s.spawned.get_mut(&key) {
                if *state != mode {
                    if is_bound && *state == 1 && mode != 1 {
                        // Bound town waypoint finished its Operating flame burst: despawn the dynamic burst so
                        // `camp_fx`'s persistent state-2 flames don't double-draw.
                        let serials = s.spawned.remove(&key).map(|e| e.1).unwrap_or_default();
                        for serial in serials {
                            streamer.despawn_dynamic(serial);
                        }
                    } else if object_refill_respawn_on() && *state != 0 && mode == 0 {
                        // Shrine/well refilled (`Opened/Operating -> Neutral`); despawn the
                        // old dynamic instances and light-only sims so fresh instances spawn below at mode 0 with `now`
                        // (restarting any root spawner killed in mode 2 with zero duplicate emitters).
                        let serials = s.spawned.remove(&key).map(|e| e.1).unwrap_or_default();
                        for serial in serials {
                            streamer.despawn_dynamic(serial);
                        }
                        s.light_only_sims.remove(&key);
                    } else {
                        for &serial in serials.iter() {
                            streamer.set_dynamic_state(serial, mode);
                        }
                        if let Some(list) = s.light_only_sims.get_mut(&key) {
                            for l in list {
                                l.mode = mode;
                                if let Some((inst, _)) = &mut l.sim {
                                    inst.cfg.object_state = Some(mode as i32);
                                }
                            }
                        }
                        *state = mode;
                        continue;
                    }
                } else {
                    continue;
                }
            }
            let def = s.defs.entry(sup.definition.clone()).or_insert_with(|| {
                let root = root.as_ref().ok_or("no game root")?;
                let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), &sup.definition).map_err(|e| e.to_string())?;
                if let Some(world) = &world { return world.definitions.resolve(root, &sup.definition, bytes); }
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                Ok(std::sync::Arc::new(resolve_definition_vfx(root, &v)))
            });
            let definition = match def {
                Ok(d) => d.clone(),
                Err(e) => {
                    if s.said.insert(format!("def {}", sup.definition)) {
                        lines.push(format!("clientportal object effects of {} WITHHELD (definition: {e})", sup.definition));
                    }
                    continue;
                }
            };
            let (q, vfx) = definition.as_ref();
            if vfx.is_empty() {
                continue;
            }
            // Town portal delay after an act change: the floor height is known only under prepared
            // windows; an object over a window that still streams in waits here. The wait is said when it ends.
            let Some(y) = ground(sup.ground_hd[0], sup.ground_hd[1]) else {
                s.waiting.entry(key).or_insert_with(std::time::Instant::now);
                continue;
            };
            if let Some(w) = s.waiting.remove(&key).map(|t| t.elapsed().as_secs_f64()).filter(|w| *w >= WAIT_SAID_S) {
                lines.push(format!("clientportal loadperf: the effects of {} (object {key:#x}) waited {w:.1} s for the floor height under the object (no prepared window there before)", sup.definition));
            }
            let [fx, y, fz] = crate::unit_ray::feet(sup.ground_hd, y); // At the object's drawn foot
            // `definition_vfx` already applies the systemic `doNotInheritRotation` rule; keep `q` as is.
            let applied_q = q.map(|v| v as f32);
            let owner = ParticleOwner { q: applied_q, state: mode };
            let mut serials = Vec::new();
            let mut light_only = Vec::new();
            let use_chronicle = chronicle(key, sup);
            for mut p in placements(key, &sup.definition, applied_q.map(f64::from), vfx, [fx, fz], y) {
                select_portal_program(&mut p, use_chronicle);
                if is_bound && mode != 1 && super::camp::fx::has_program(&p.filename) {
                    continue;
                }
                if is_light_only_object_fx(&p.filename) {
                    let world: crate::map_particles::M4 = std::array::from_fn(|k| p.world[k / 4][k % 4] as f32);
                    let effect_id = 0x4D00_0000i32.wrapping_add(((key as i32 & 0xFFFF) * 16) + light_only.len() as i32);
                    light_only.push(LightOnlyObject {
                        filename: p.filename.clone(),
                        world,
                        owner_q: applied_q,
                        mode,
                        effect_id,
                        sim: None,
                    });
                    continue;
                }
                let start = match portal_clocks.get(&key) {
                    Some(&(prior, start)) if prior == mode && matches!(mode, 1 | 2)
                        && (p.filename.eq_ignore_ascii_case(BASE_PORTAL_FX)
                            || p.filename.eq_ignore_ascii_case(CHRONICLE_PORTAL_FX)) => start,
                    _ => now,
                };
                ensure_lazy_program(streamer, root.as_deref(), &p.filename, &mut lines);
                match streamer.spawn_dynamic(&p, owner.clone(), start) {
                    Ok(serial) => {
                        serials.push(serial);
                        if s.said.insert(format!("on {}", p.effect_key())) {
                            lines.push(format!("clientportal object effect {} on {} (server object, mode {mode} as __a_ObjectState HYPOTHESIS; D2R_OBJECT_FX=0 off)", p.filename.rsplit('/').next().unwrap_or(""), sup.definition));
                        }
                    }
                    Err(e) => {
                        if s.said.insert(format!("refused {}", p.effect_key())) {
                            lines.push(format!("clientportal object effect {} on {} WITHHELD ({e})", p.filename.rsplit('/').next().unwrap_or(""), sup.definition));
                        }
                    }
                }
            }
            if !light_only.is_empty() {
                s.light_only_sims.insert(key, light_only);
            }
            if use_chronicle {
                s.spawned_chronicle_portals.insert(key);
            }
            s.spawned.insert(key, (sup.clone(), serials, mode));
        }
        lines
    })
}

/// `missiles.txt` row 288 (`cairnstones`) storm timing at 25 Hz:
/// - `Range = 300` frames (12.0 s)
/// - `Param1 = CltParam1 = 40` frames (1.6 s opening delay while `cairn_success` plays and closing fade)
/// - Active storm window: `1.6 s .. 10.4 s`, with the 5-stone lightning crescendo from `5.4 s .. 10.4 s`
///   spanning Red Portal spawn at `6.4 s` (`Param5 = 100` + `Param1 = 40` remaining).
const CAIRN_STORM_OPEN_S: f64 = 1.6;
const CAIRN_STORM_CRESCENDO_S: f64 = 5.4;
const CAIRN_STORM_CLOSE_S: f64 = 10.4;
const CAIRN_STORM_DURATION_S: f64 = 12.0;
const CAIRN_BOLT_FX: &str = "data/hd/vfx/particles/missiles/lightningbolt_big/lightning_bolt_big_cairn.particles";
const CAIRN_GROUND_FX: &str = "data/hd/vfx/particles/missiles/lightning_strike/lightning_cairn.particles";

fn cairn_storm_spawn_at(
    streamer: &mut ParticleStreamer,
    root: Option<&Path>,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    storm: &mut CairnStorm,
    gx: f32,
    gz: f32,
    include_ground: bool,
    now: f64,
    lines: &mut Vec<String>,
) -> Option<[f32; 3]> {
    let gy = ground(gx, gz)?;
    let [fx, y, fz] = crate::unit_ray::feet([gx, gz], gy);
    let owner = ParticleOwner { q: [0., 0., 0., 1.], state: 0 };
    let bolt_key = 0x00CA_0001_0000_0000u64 | u64::from(storm.seq);
    let bolt_vfx = [
        Vfx {
            entity: "cairn_stones_bolt".into(),
            filename: CAIRN_BOLT_FX.into(),
            local: [0., 0., 0.],
            hard_kill: false,
        },
        Vfx {
            entity: "cairnstonesground".into(),
            filename: CAIRN_GROUND_FX.into(),
            local: [0., 4.0, 0.], // cairnstonesground.json TransformDefinitionComponent position.y = 4.0
            hard_kill: false,
        },
    ];
    let wanted = if include_ground { &bolt_vfx[..] } else { &bolt_vfx[..1] };
    for p in placements(bolt_key, "cairnstones", [0., 0., 0., 1.], wanted, [fx, fz], y) {
        ensure_lazy_program(streamer, root, &p.filename, lines);
        if let Ok(serial) = streamer.spawn_dynamic(&p, owner.clone(), now) {
            storm.live_bolts.push((serial, now));
        }
    }
    storm.seq = storm.seq.wrapping_add(1);
    Some([fx, y, fz])
}

/// Advance an armed `missiles.txt` row 288 (`cairnstones`) lightning storm centered on the supplied
/// Cairn Stones (`stone_alpha..stone_lambda`).
fn cairn_storm_frame(
    s: &mut State,
    streamer: &mut ParticleStreamer,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    now: f64,
    lines: &mut Vec<String>,
) {
    let Some(mut storm) = s.cairn_storm.take() else {
        return;
    };
    let start = *storm.started.get_or_insert(now);
    // Despawn bolts whose animation finished (`cairn stones bolt` Range = 9 frames = 0.36 s; fades by 0.75 s).
    storm.live_bolts.retain(|&(serial, born)| {
        if now - born >= 0.75 || !streamer.resident(serial) {
            streamer.despawn_dynamic(serial);
            false
        } else {
            true
        }
    });
    // Positions and centroid of supplied Cairn Stones (`stone_alpha..stone_lambda`).
    let mut stones: Vec<[f32; 2]> = Vec::new();
    let mut sum = [0.0f32; 2];
    let mut count = 0u32;
    for sup in s.supplied.values() {
        let d = sup.definition.to_ascii_lowercase();
        if d.contains("/env_stone/stone_") {
            stones.push(sup.ground_hd);
            sum[0] += sup.ground_hd[0];
            sum[1] += sup.ground_hd[1];
            count += 1;
        } else if d.contains("portal_permanent") {
            sum[0] += sup.ground_hd[0];
            sum[1] += sup.ground_hd[1];
            count += 1;
        }
    }
    let root = s.root.clone();
    // Pre-bind both lightning programs during the opening delay so the first strike has no hitch.
    if !storm.warmed {
        storm.warmed = true;
        ensure_lazy_program(streamer, root.as_deref(), CAIRN_BOLT_FX, lines);
        ensure_lazy_program(streamer, root.as_deref(), CAIRN_GROUND_FX, lines);
    }
    let elapsed = now - start;
    if count > 0 && elapsed >= CAIRN_STORM_OPEN_S && elapsed < CAIRN_STORM_CLOSE_S {
        let center = [sum[0] / count as f32, sum[1] / count as f32];
        // Random outer/ring sky bolts (`CltSubMissile1` + `CltSubMissile2`) across the active storm window.
        let bolt_cap = if elapsed >= CAIRN_STORM_CRESCENDO_S { 48 } else { 16 };
        if now >= storm.next_bolt && storm.live_bolts.len() < bolt_cap {
            let h = storm.seq.wrapping_mul(2654435761);
            let angle = (h & 0xFFFF) as f32 * (std::f32::consts::TAU / 65536.0);
            let frac = ((h >> 16) & 0xFFFF) as f32 / 65536.0;
            let radius = 4.0 + 14.0 * frac.sqrt();
            let gx = center[0] + radius * angle.cos();
            let gz = center[1] + radius * angle.sin();
            let was_first = storm.seq == 0;
            let include_ground = storm.seq % 2 == 0;
            if let Some([fx, y, fz]) = cairn_storm_spawn_at(
                streamer,
                root.as_deref(),
                ground,
                &mut storm,
                gx,
                gz,
                include_ground,
                now,
                lines,
            ) {
                if was_first {
                    lines.push(format!(
                        "cairn: Cairn Stones lightning storm started at ({fx:.1}, {y:.1}, {fz:.1}) over {} stone(s)",
                        stones.len().max(count as usize)
                    ));
                }
                storm.next_bolt = now + 0.22;
            }
        }
        // Crescendo (`5.4 s .. 10.4 s`, spanning Red Portal open at `6.4 s`): continuous sky lightning pillars
        // onto all 5 Cairn Stones plus ground arcs across the stone ring.
        if elapsed >= CAIRN_STORM_CRESCENDO_S && !stones.is_empty() && now >= storm.next_pillar && storm.live_bolts.len() < 48 {
            for (idx, &[sx, sz]) in stones.iter().enumerate() {
                let _ = cairn_storm_spawn_at(
                    streamer,
                    root.as_deref(),
                    ground,
                    &mut storm,
                    sx,
                    sz,
                    idx == 0 || idx == 2,
                    now,
                    lines,
                );
            }
            storm.next_pillar = now + 0.22;
        }
    }
    if elapsed < CAIRN_STORM_DURATION_S || !storm.live_bolts.is_empty() {
        s.cairn_storm = Some(storm);
    }
}

/// Spawn and retire one-shot `S2C 0x89` quest bursts anchored on their object.
fn quest_bursts_frame(
    s: &mut State,
    streamer: &mut ParticleStreamer,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    now: f64,
    lines: &mut Vec<String>,
) {
    if s.quest_bursts.is_empty() {
        return;
    }
    let mut bursts = std::mem::take(&mut s.quest_bursts);
    bursts.retain_mut(|b| {
        let armed = *b.armed_at.get_or_insert(now);
        if b.started.is_none() {
            if now - armed < b.delay_s {
                return true;
            }
            let by_obj = (!b.anchor_substr.is_empty())
                .then(|| s.supplied.values().find(|sup| sup.definition.to_ascii_lowercase().contains(b.anchor_substr)).map(|sup| sup.ground_hd))
                .flatten();
            let ground_hd = match by_obj.or(b.anchor_pos).or_else(|| b.use_hero_anchor.then_some(s.hero_ground_hd).flatten()) {
                Some(p) => p,
                None => return false,
            };
            let Some(gy) = ground(ground_hd[0], ground_hd[1]) else {
                return true;
            };
            let [fx, y, fz] = crate::unit_ray::feet(ground_hd, gy);
            let owner = ParticleOwner { q: [0., 0., 0., 1.], state: 0 };
            let vfx: Vec<Vfx> = b
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| Vfx {
                    entity: format!("{}_{i}", b.tag),
                    filename: item.file.to_ascii_lowercase(),
                    local: item.local,
                    hard_kill: false,
                })
                .collect();
            let root = s.root.clone();
            for p in placements(b.key_seed, b.tag, [0., 0., 0., 1.], &vfx, [fx, fz], y) {
                ensure_lazy_program(streamer, root.as_deref(), &p.filename, lines);
                if let Ok(serial) = streamer.spawn_dynamic(&p, owner.clone(), now) {
                    b.serials.push(serial);
                }
            }
            lines.push(format!("quest: {} burst spawned {} effect(s) at ({:.1}, {:.1}, {:.1})", b.tag, b.serials.len(), fx, y, fz));
            b.started = Some(now);
        }
        let elapsed = now - b.started.unwrap_or(now);
        if elapsed >= b.duration_s {
            for serial in b.serials.drain(..) {
                streamer.despawn_dynamic(serial);
            }
            false
        } else {
            true
        }
    });
    s.quest_bursts = bursts;
}

/// The shrine type overlay above each unused magic shrine ([`SHRINE_ICONS`]): its HD
/// overlay definition's entities at the object's drawn foot (the same origin as the object's own effects), shown in
/// mode 0 and removed in any other mode (the classic object table rule). Owner rotation: the object definition's root
/// `rotationOverride` when it is loaded, else the pack rotation.
fn icons(s: &mut State, streamer: &mut ParticleStreamer, world: &Option<std::sync::Arc<WorldObjects>>, root: Option<&Path>, ground: &dyn Fn(f32, f32) -> Option<f32>, now: f64, lines: &mut Vec<String>) {
    let on = shrine_icons_on();
    let mut want: BTreeMap<u64, &'static str> = BTreeMap::new();
    if on {
        for &key in s.supplied.keys() {
            let (mode, code) = match world {
                Some(world) => (world.inputs.mode(key).map(|row| row.0), world.inputs.shrine(key)),
                None => (s.modes.get(&key).copied(), s.shrines.get(&key).copied()),
            };
            if let (0, Some(def)) = (mode.unwrap_or(0), code.and_then(shrine_icon)) {
                want.insert(key, def);
            }
        }
    }
    if live_icons_on() {
        live_icons(s, streamer, root, ground, &want, lines);
        return;
    }
    let keys: Vec<u64> = s.icons.keys().copied().collect();
    for key in keys {
        let keep = want.get(&key).is_some_and(|d| *d == s.icons[&key].0) && s.icons[&key].1.iter().all(|&serial| streamer.resident(serial));
        if !keep {
            for serial in s.icons.remove(&key).map(|e| e.1).unwrap_or_default() {
                streamer.despawn_dynamic(serial);
            }
        }
    }
    for (key, definition) in want {
        if s.icons.contains_key(&key) {
            continue;
        }
        let Some(sup) = s.supplied.get(&key).cloned() else { continue };
        let def = s.defs.entry(definition.to_string()).or_insert_with(|| {
            let root = root.ok_or("no game root")?;
            let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), definition).map_err(|e| e.to_string())?;
            if let Some(world) = world { return world.definitions.resolve(root, definition, bytes); }
            let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            Ok(std::sync::Arc::new(resolve_definition_vfx(root, &v)))
        });
        let overlay = match def {
            Ok(d) => d.clone(),
            Err(e) => {
                if s.said.insert(format!("icon def {definition}")) {
                    lines.push(format!("clientportal shrine type overlay {definition} WITHHELD (definition: {e})"));
                }
                s.icons.insert(key, (definition.to_string(), Vec::new()));
                continue;
            }
        };
        let q = s.defs.get(&sup.definition).and_then(|d| d.as_ref().ok()).map_or([0., 0., 0., 1.], |d| d.0);
        let Some(y) = ground(sup.ground_hd[0], sup.ground_hd[1]) else { continue };
        let [fx, y, fz] = crate::unit_ray::feet(sup.ground_hd, y);
        // The overlay.txt height term of an object overlay ([`object_overlay_lift_hd`]).
        let terms = s.overlay_terms.get_or_insert_with(|| {
            let root = root.ok_or("no game root")?;
            let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), "data/global/excel/overlay.txt").map_err(|e| e.to_string())?;
            overlay_object_terms(&String::from_utf8_lossy(&bytes))
        });
        let row = Path::new(definition).file_stem().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        let term = match terms {
            Ok(t) => t.get(&row).copied(),
            Err(e) => {
                if s.said.insert("icon heights".into()) {
                    lines.push(format!("clientportal shrine type overlay heights unavailable ({e}); no height term"));
                }
                None
            }
        };
        let lift = term.map_or(0., object_overlay_lift_hd);
        if s.said.insert(format!("icon height {row}")) {
            lines.push(format!("clientportal shrine type overlay {row}: overlay.txt Yoffset+Height1 {term:?} -> {lift:+.2} HD on the up axis (D2R_OBJECT_OVERLAY_HEIGHT=0 off)"));
        }
        let y = y + lift;
        let owner = ParticleOwner { q: q.map(|v| v as f32), state: 0 };
        let mut serials = Vec::new();
        for mut p in placements(key, definition, overlay.0, &overlay.1, [fx, fz], y) {
            p.id |= ICON_ID;
            p.entity = format!("{} shrine type overlay", p.entity);
            ensure_lazy_program(streamer, root, &p.filename, lines);
            match streamer.spawn_dynamic(&p, owner.clone(), now) {
                Ok(serial) => {
                    serials.push(serial);
                    if s.said.insert(format!("icon on {definition}")) {
                        lines.push(format!("clientportal shrine type overlay {definition} above {} (mode 0; D2R_SHRINE_ICON=0 off)", sup.definition));
                    }
                }
                Err(e) => {
                    if s.said.insert(format!("icon refused {definition}")) {
                        lines.push(format!("clientportal shrine type overlay {definition} WITHHELD ({e})"));
                    }
                }
            }
        }
        s.icons.insert(key, (definition.to_string(), serials));
    }
}

/// The shrine icon was reported below and left of its intended position, centred above the shrine.
/// The shrine type overlay is drawn as a live instance of the connected 0x11 overlay path (the one the held shrine
/// state overlay above a hero uses), on the real game camera, instead of the prepared object pack.
/// SOURCE (Orientation14): the overlay programs' layer 5
/// birth stores `-2.5 * view.direction` and the update adds it to the sheet position. On the game camera that offset
/// lies along the view ray, so the sheet stays centred over its anchor. The prepared object pack is simulated under
/// the probe camera (identity rotation, `view.direction` = (0, 0, -1)), which baked the offset 2.5 units along +Z:
/// on the game camera that is down and to the left on screen, the reported offset (CPU test
/// `probe_view_bakes_the_icon_offset_down_and_left`). Anchor: the object's drawn foot, the overlay.txt
/// height term ([`object_overlay_lift_hd`]) and the definition's entity transform (plan offset). The owner
/// rotation is the object's root rotation, as the pack owner had. The held program restarts at its end (the hold's
/// HOST POLICY replay). Off: `D2R_SHRINE_ICON_LIVE=0` (the prepared pack).
fn live_icons_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SHRINE_ICON_LIVE").map_or(true, |v| v.trim() != "0"))
}

/// The static owner of a live shrine type overlay: no path, the object's root rotation.
struct IconOwner {
    q: [f32; 4],
}

impl crate::map_particles::castapi::EffectMotion for IconOwner {
    fn path(&self, _t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.; 3], [0., 0., 1.])
    }
    fn speed_at(&self, _t: f32) -> f32 {
        0.
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some(self.q)
    }
}

/// Extracts a shrine's `entity_torso` XZ `TransformDefinitionComponent.position`
/// rotated into world XZ by the shrine's applied root rotation so floating shrine icons center over
/// shrines with shifted `entity_torso` (e.g. `stele_shrine`, `desert_shrine_00`, `desert_shrine_02`).
/// Off: `D2R_SHRINE_ICON_TORSO_OFFSET=0`.
pub fn shrine_torso_world_xz_offset(def_path: &str, def: &Value) -> [f32; 2] {
    if std::env::var_os("D2R_SHRINE_ICON_TORSO_OFFSET").is_some_and(|v| v == "0") {
        return [0.0, 0.0];
    }
    let num = |v: &Value, d: f32| v.as_f64().map_or(d, |x| x as f32);
    let mut root_q = [0.0_f32, 0.0, 0.0, 1.0];
    let mut do_not_inherit = None;
    let mut torso_pos = [0.0_f32; 3];
    for e in def["entities"].as_array().into_iter().flatten() {
        let name = e["name"].as_str().unwrap_or("");
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        for c in &comps {
            if c["type"] == "UnitRootComponent" {
                if c["rotationOverride"].is_object() {
                    let r = &c["rotationOverride"];
                    root_q = [num(&r["x"], 0.), num(&r["y"], 0.), num(&r["z"], 0.), num(&r["w"], 1.)];
                }
                do_not_inherit = c["doNotInheritRotation"].as_bool();
            }
        }
        if name.eq_ignore_ascii_case("entity_torso")
            && comps.iter().any(|c| c["type"] == "ModelDefinitionComponent")
            && let Some(tr) = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent")
        {
            torso_pos = ["x", "y", "z"].map(|a| num(&tr["position"][a], 0.));
        }
    }
    if torso_pos[0].abs() < 1e-4 && torso_pos[2].abs() < 1e-4 {
        return [0.0, 0.0];
    }
    let q = crate::object_pick::applied_root_rotation_rule(def_path, do_not_inherit, root_q);
    let rot = rotate([q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64], torso_pos.map(f64::from));
    [rot[0] as f32, rot[2] as f32]
}

fn live_icons(s: &mut State, streamer: &mut ParticleStreamer, root: Option<&Path>, ground: &dyn Fn(f32, f32) -> Option<f32>, want: &BTreeMap<u64, &'static str>, lines: &mut Vec<String>) {
    use crate::map_particles::cast::CastFx;
    let live = |streamer: &ParticleStreamer, serial: u64| streamer.casts.iter().any(|fx| fx.serial() == serial && !fx.report.finished);
    let keys: Vec<u64> = s.live_icons.keys().copied().collect();
    for key in keys {
        let (definition, serial) = s.live_icons[&key].clone();
        if want.get(&key).is_some_and(|d| *d == definition) && live(streamer, serial) {
            continue;
        }
        s.live_icons.remove(&key);
        if let Some(fx) = streamer.casts.iter_mut().find(|fx| fx.serial() == serial) {
            fx.hard_kill();
        }
    }
    for (&key, &definition) in want {
        if s.live_icons.contains_key(&key) {
            continue;
        }
        let Some(asset) = crate::world_frame::unit_overlay::HOLDS.iter().find(|a| a.definition == definition) else { continue };
        if !CastFx::unit_overlay_ready(&streamer.catalogue, asset.id) {
            continue;
        }
        let Some(sup) = s.supplied.get(&key).cloned() else { continue };
        let Some(y) = ground(sup.ground_hd[0], sup.ground_hd[1]) else { continue };
        let torso_off = *s.torso_offsets.entry(sup.definition.clone()).or_insert_with(|| {
            let Some(root) = root else { return [0.0, 0.0] };
            let Ok(bytes) = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), &sup.definition) else {
                return [0.0, 0.0];
            };
            let Ok(v) = serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) else {
                return [0.0, 0.0];
            };
            shrine_torso_world_xz_offset(&sup.definition, &v)
        });
        let [fx, y, fz] = crate::unit_ray::feet([sup.ground_hd[0] + torso_off[0], sup.ground_hd[1] + torso_off[1]], y);
        let terms = s.overlay_terms.get_or_insert_with(|| {
            let root = root.ok_or("no game root")?;
            let bytes = d2r_assets::gamefiles::read_under(&root.join(".local/extracted"), "data/global/excel/overlay.txt").map_err(|e| e.to_string())?;
            overlay_object_terms(&String::from_utf8_lossy(&bytes))
        });
        let term = terms.as_ref().ok().and_then(|t| t.get(&asset.name.to_ascii_lowercase()).copied());
        let lift = term.map_or(0., object_overlay_lift_hd);
        let q = s.defs.get(&sup.definition).and_then(|d| d.as_ref().ok()).map_or([0., 0., 0., 1.], |d| d.0.map(|v| v as f32));
        let owner = std::sync::Arc::new(IconOwner { q });
        // Mana shrine height correction: overlay_effects already adds the overlay.txt
        // Yoffset + Height1 lift via `shared_heights().lift(&plan.program, OverlayHeight::Other)`.
        // Previously this checked `shared_heights().lift(&asset.name, other)`, which always returned 0
        // because `shared_heights` is keyed by program path, doubling the -1.43 HD lowering on every live
        // shrine icon. Apply `own_lift` only when the shared height table is unavailable.
        let other = crate::classfx::barbarian_warcries::OverlayHeight::Other;
        let barb_lift = if crate::classfx::barbarian_warcries::shared_heights().is_some() { lift } else { 0. };
        let own_lift = if barb_lift != 0. { 0. } else { lift };
        match CastFx::overlay_effects(&streamer.catalogue, asset.id, [fx, y + own_lift, fz], owner, other) {
            Ok(effect) => {
                if s.said.insert(format!("live icon {definition}")) {
                    lines.push(format!("clientportal shrine type overlay {definition} live above {} (overlay.txt Yoffset+Height1 {term:?} -> {lift:+.2} HD, shared lift {barb_lift:+.2}, own lift {own_lift:+.2}, owner q {q:?}; D2R_SHRINE_ICON_LIVE=0 pack)", sup.definition));
                }
                s.live_icons.insert(key, (definition.to_string(), effect.serial()));
                streamer.casts.push(effect);
            }
            Err(e) => {
                if s.said.insert(format!("live icon refused {definition}")) {
                    lines.push(format!("clientportal shrine type overlay {definition} live WITHHELD ({e})"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The probe camera's `view.direction` (identity view, `ViewInput::camera` column 1) is (0, 0, -1);
    /// the program's `-2.5 * view.direction` is then +2.5 Z. On the game camera (forward (-0.612, -0.5, -0.612),
    /// the unit ray's direction) +Z projects down and to the left on screen; along the game camera's own forward
    /// the offset has no screen component.
    #[test]
    fn shrine_icon_torso_offset_centers_over_stele_and_desert_shrines() {
        let stele: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [{"type": "UnitRootComponent", "doNotInheritRotation": false, "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}}]},
                {"name": "entity_torso", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "torso.model"},
                    {"type": "TransformDefinitionComponent", "position": {"x": 1.0, "y": 0.0, "z": 2.0}}
                ]}
            ]
        });
        let off = shrine_torso_world_xz_offset("data/hd/objects/shrines_other/stele_shrine.json", &stele);
        // Non-vfx_only object keeps identity root rotation -> exact [1.0, 2.0] XZ offset.
        assert!((off[0] - 1.0).abs() < 1e-4 && (off[1] - 2.0).abs() < 1e-4, "stele offset {off:?}");

        let horn: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [{"type": "UnitRootComponent", "doNotInheritRotation": false}]},
                {"name": "entity_torso", "components": [{"type": "ModelDefinitionComponent", "filename": "torso.model"}]}
            ]
        });
        assert_eq!(shrine_torso_world_xz_offset("data/hd/objects/shrines_other/horn_shrine.json", &horn), [0.0, 0.0]);
    }

    #[test]
    fn probe_view_bakes_the_icon_offset_down_and_left() {
        let probe = d2r_particles::pvm::runtime::ViewInput::probe([3., 2., -8.]);
        let direction = probe.camera().1[1];
        assert_eq!(direction, [0., 0., -1.]);
        let offset = direction.map(|c| -2.5 * c);
        let forward = [-0.612_372_4_f32, -0.5, -0.612_372_4];
        let right = [std::f32::consts::FRAC_1_SQRT_2, 0., -std::f32::consts::FRAC_1_SQRT_2];
        let up = [right[1] * forward[2] - right[2] * forward[1], right[2] * forward[0] - right[0] * forward[2], right[0] * forward[1] - right[1] * forward[0]];
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        assert!(up[1] > 0., "{up:?}");
        assert!(dot(offset, right) < -1.7 && dot(offset, up) < -0.8, "right {} up {}", dot(offset, right), dot(offset, up));
        let along = forward.map(|c| -2.5 * c);
        assert!(dot(along, right).abs() < 1e-5 && dot(along, up).abs() < 1e-5);
    }

    /// A clean note is kept per entry output digest and executable; another executable or
    /// entry starts empty.
    #[test]
    fn clean_note_holds_for_its_entry_and_executable_only() {
        let cache = std::env::temp_dir().join(format!("d2r-objfx-memo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let entry = |sha: &str| prepared::Entry { kind: "objfx".into(), dir: cache.join("objfx@id").join("h"), files: [("bundles/fx-a.pack".to_string(), (3, sha.to_string()))].into(), converted: false, seconds: 0. };
        let mut m = CleanMemo::open_as(&cache, &entry("aa"), Some("10-20".into()));
        assert!(!m.knows("fx-a"));
        m.note("fx-a");
        m.store();
        assert!(!cache.join("objfx@id").exists(), "nothing written into the entry");
        let again = CleanMemo::open_as(&cache, &entry("aa"), Some("10-20".into()));
        assert!(again.knows("fx-a") && !again.knows("fx-b") && !again.dirty);
        assert!(!CleanMemo::open_as(&cache, &entry("aa"), Some("10-21".into())).knows("fx-a"), "another executable checks again");
        assert!(!CleanMemo::open_as(&cache, &entry("bb"), Some("10-20".into())).knows("fx-a"), "another entry checks again");
        let none = CleanMemo::open_as(&cache, &entry("aa"), None);
        assert!(!none.knows("fx-a") && none.path.is_none());
        // a second executable's note leaves the first one's in the file; the oldest goes after EXES executables
        let mut other = CleanMemo::open_as(&cache, &entry("aa"), Some("10-21".into()));
        other.note("fx-b");
        other.store();
        assert!(CleanMemo::open_as(&cache, &entry("aa"), Some("10-20".into())).knows("fx-a"), "the first executable's note is kept");
        let second = CleanMemo::open_as(&cache, &entry("aa"), Some("10-21".into()));
        assert!(second.knows("fx-b") && !second.knows("fx-a"));
        for n in 0..CleanMemo::EXES - 1 {
            let mut m = CleanMemo::open_as(&cache, &entry("aa"), Some(format!("11-{n}")));
            m.note("fx-c");
            m.store();
        }
        assert!(!CleanMemo::open_as(&cache, &entry("aa"), Some("10-20".into())).knows("fx-a"), "the oldest note went");
        assert!(CleanMemo::open_as(&cache, &entry("aa"), Some("10-21".into())).knows("fx-b"));
        // a file of the earlier one-executable form is read
        let path = second.path.clone().unwrap();
        std::fs::write(&path, json!({"exe": "9-9", "clean": ["fx-a"]}).to_string()).unwrap();
        assert!(CleanMemo::open_as(&cache, &entry("aa"), Some("9-9".into())).knows("fx-a"));
        let _ = std::fs::remove_dir_all(&cache);
    }

    /// Every shrine code with a type overlay names a held overlay row whose single program is packed in
    /// the base entry at Neutral (0); health and mana codes and unknown codes carry none.
    #[test]
    fn object_overlays_take_yoffset_plus_height1() {
        let text = ["overlay\tFilename\tVersion\tFrames\tCharacter\tPreDraw\t1ofN\tDir\tOpen\tBeta\tXoffset\tYoffset\tHeight1\tHeight2", "shrine_skill\tx\t0\t1\t\t0\t1\t0\t0\t0\t0\t0\t14\t0", "Sanctuaryfront\tx\t0\t1\t\t0\t1\t0\t0\t0\t0\t-1\t0\t0"].join("
");
        let t = overlay_object_terms(&text).unwrap();
        assert_eq!(t.get("shrine_skill"), Some(&14));
        assert_eq!(t.get("sanctuaryfront"), Some(&-1));
        assert!((object_overlay_lift_hd(14) + 1.428_869).abs() < 1e-4, "Height1 14: 1.43 HD lower");
    }

    #[test]
    fn shrine_codes_map_to_packed_type_overlays() {
        assert_eq!(shrine_icon(12), Some("data/hd/overlays/common/shrine_skill.json"));
        assert_eq!(shrine_icon(15), Some("data/hd/overlays/common/shrine_experience.json"));
        for code in [0u8, 1, 2, 3, 4, 5, 16, 17, 22, 255] {
            assert_eq!(shrine_icon(code), None, "code {code}");
        }
        let base = ObjectFxPrep { lit: true, shrines: false };
        for &(code, name) in &SHRINE_ICONS {
            let def = shrine_icon(code).unwrap_or_else(|| panic!("code {code}: no held overlay row {name}"));
            assert!(def.ends_with(&format!("/{name}.json")), "{def}");
            let dir = format!("data/hd/vfx/particles/overlays/common/{name}/");
            let packed: Vec<_> = PROGRAMS.iter().filter(|p| p.0.starts_with(&dir)).collect();
            assert_eq!(packed.len(), 1, "{name}: {packed:?}");
            assert!(base.wants(packed[0].1) && packed[0].2 == 0, "{packed:?}");
        }
    }

    /// The placement matrix turns the effect's local frame by the root rotation (column-major, the
    /// translation unchanged); off, it is translation only.
    #[test]
    fn placement_carries_the_root_rotation() {
        let q = [0.0, 0.3826834, 0.0, 0.9238795];
        let vfx = [Vfx { entity: "entity_root".into(), filename: "x.particles".into(), local: [0.; 3], hard_kill: false }];
        let on = placements_with(1, "d", q, &vfx, [10., 20.], 1., true)[0].clone();
        let off = placements_with(1, "d", q, &vfx, [10., 20.], 1., false)[0].clone();
        assert_eq!(on.world[3], off.world[3]);
        assert_eq!(off.world[0], [1., 0., 0., 0.]);
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let x = on.world[0];
        assert!((x[0] - s).abs() < 1e-6 && x[1].abs() < 1e-6 && (x[2] + s).abs() < 1e-6, "{x:?}");
        assert!((on.world[1][1] - 1.).abs() < 1e-6);
    }

    /// A shrine type overlay placement keeps the object host flag and never shares an id with the
    /// object's own placements.
    #[test]
    fn shrine_type_overlay_ids_are_their_own() {
        let vfx = [Vfx { entity: "entity_root".into(), filename: "x.particles".into(), local: [0., 14., 0.], hard_kill: true }];
        let p = placements(0x1234, "d", [0., 0., 0., 1.], &vfx, [10., 20.], 1.)[0].clone();
        let icon = p.id | ICON_ID;
        assert_ne!(icon, p.id);
        assert_eq!(icon & DYN_ID, DYN_ID);
        assert_eq!(p.world[3], [10., 15., 20., 1.], "the overlay root height above the object's foot");
    }

    #[test]
    fn portal_definition_places_its_program_at_the_object() {
        let def = json!({"entities": [{"name": "entity_root", "components": [
            {"type": "UnitRootComponent", "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}},
            {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_NewStuff.particles", "hardKillOnDestroy": false}
        ]}, {"name": "entity_head", "components": [{"type": "ModelDefinitionComponent", "filename": "head.model"}]}]});
        let (q, vfx) = definition_vfx(&def);
        assert_eq!(vfx.len(), 1);
        let p = placements(0x1000000300000027, "data/hd/objects/vfx_only/town_portal.json", q, &vfx, [930.0, 1650.0], 0.5);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].effect_key(), PROGRAMS[0].0, "the catalogue key of the definition's program");
        assert_eq!(p[0].position(), [930.0, 0.5 + PORTAL_GROUND_LIFT_HD, 1650.0]);
        assert_eq!(p[0].world[0], [1.0, 0.0, 0.0, 0.0], "portal world basis stays identity so owner_q (+45 deg) is not double-rotated");
        assert_eq!(p[0].window, (80, 160));
        assert!(p[0].id & DYN_ID == DYN_ID);
    }

    #[test]
    fn chronicle_portal_switch_preserves_age_within_one_native_advance() {
        let age = |birth, budget| crate::map_particles::placement_frame(
            20., portal_switch_start(20., birth, budget),
        );
        assert_eq!(age(20., 120), 0);
        assert_eq!(age(19.5, 120), 30);
        assert_eq!(age(0., 120), 119);
        assert_eq!(age(0., 4), 3);
        assert_eq!(age(0., 0), 0);
        assert_eq!(age(21., 120), 0);
    }

    #[test]
    fn chronicle_portal_repeated_long_lived_switches_leave_no_replay_debt() {
        use crate::map_particles::placement_frame;
        // Match the fixed-step diagnostic. An old pair changes together, then
        // changes again after one presentation and after a long residence.
        let dt = f64::from(1.0_f32 / 25.);
        for budget in [1_usize, 4, 120] {
            let mut births = [0., 1.];
            for now in [3600., 3600. + dt, 86400., 604800.] {
                let mut total = 0;
                for birth in &mut births {
                    *birth = portal_switch_start(now, *birth, budget);
                    let steps = placement_frame(now, *birth) + 1;
                    assert_eq!(steps, budget);
                    total += steps;
                    // A second switch at the same clock cannot shift the birth again.
                    assert_eq!(portal_switch_start(now, *birth, budget), *birth);
                    let next = placement_frame(now + dt, *birth) + 1;
                    assert_eq!(next - steps, placement_frame(now + dt, now));
                }
                assert_eq!(total, 2 * budget);
            }
        }
    }

    #[test]
    fn chronicle_portal_selection_is_per_owner_and_reversible() {
        let vfx = [Vfx { entity: "entity_root".into(), filename: BASE_PORTAL_FX.to_ascii_uppercase(), local: [0.; 3], hard_kill: false }];
        let inputs = super::super::object_state::Inputs::default();
        let place = |key, available| {
            let mut p = placements(key, TOWN_PORTAL, [0., 0., 0., 1.], &vfx, [12., 15.], 0.5).remove(0);
            select_portal_program(&mut p, use_chronicle_portal(TOWN_PORTAL, key, available, Some(&inputs)));
            p
        };
        assert!(!use_chronicle_portal(TOWN_PORTAL, 11, true, None));
        let base = place(11, true);
        inputs.set_chronicle_portal(11, true);
        let selected = place(11, true);
        assert_eq!(base.effect_key(), BASE_PORTAL_FX);
        assert_eq!(selected.effect_key(), CHRONICLE_PORTAL_FX);
        assert_eq!(selected.world, base.world);
        assert_eq!(selected.id, base.id);
        assert_eq!(selected.hard_kill_on_destroy, base.hard_kill_on_destroy);
        assert_eq!(place(12, true).effect_key(), BASE_PORTAL_FX);
        assert_eq!(place(11, false).effect_key(), BASE_PORTAL_FX);
        inputs.set_chronicle_portal(11, false);
        assert_eq!(place(11, true), base);
    }

    #[test]
    fn chronicle_portal_excludes_red_definitions_and_programs() {
        let inputs = super::super::object_state::Inputs::default();
        inputs.set_chronicle_portal(1, true);
        for name in ["portal_permanent", "permanent_portal_2", "cain_portal", "guild_portal", "really_the_last_portal", "not_kidding_last_portal"] {
            let definition = format!("data/hd/objects/vfx_only/{name}.json");
            assert!(!use_chronicle_portal(&definition, 1, true, Some(&inputs)));
        }
        let red: Vec<_> = PROGRAMS.iter().filter(|p| p.1.ends_with("portal_h")).collect();
        assert_eq!(red.len(), 2);
        for &(filename, _, _) in red {
            let vfx = [Vfx { entity: "entity_root".into(), filename: filename.into(), local: [0.; 3], hard_kill: false }];
            let mut p = placements(1, TOWN_PORTAL, [0., 0., 0., 1.], &vfx, [0.; 2], 0.).remove(0);
            select_portal_program(&mut p, true);
            assert_eq!(p.filename, filename);
        }
    }

    /// the base entry holds the town portal, the round 1319h red portals and the Den shrine, the shrine
    /// entry every `1319*` program;
    /// together they cover `PROGRAMS` once, and the kinds differ.
    #[test]
    fn split_entries() {
        for lit in [true, false] {
            let (base, shrines) = (ObjectFxPrep { lit, shrines: false }, ObjectFxPrep { lit, shrines: true });
            let b: Vec<&str> = PROGRAMS.iter().filter(|p| base.wants(p.1)).map(|p| p.1).collect();
            let s = PROGRAMS.iter().filter(|p| shrines.wants(p.1)).count();
            // Shrine icons, forest_altar, wells/fountains, Cairn Stones, quest VFX.
            assert_eq!(b[..5], ["1314townportal", "chronicleportal", "redportal_h", "redversionportal_h", "1314shrinecave1"]);
            assert_eq!(b.len(), 82);
            assert!(b[5..15].iter().all(|k| k.starts_with("1204icon")), "{b:?}");
            assert_eq!(b[15], "1204forestaltar");
            assert!(b[16..].iter().all(|k| k.starts_with("1204") || k.starts_with("ev")), "{b:?}");
            assert_eq!(b.len() + s, PROGRAMS.len());
            assert_ne!(base.kind(), shrines.kind());
        }
    }

    /// CPU (installed game, prepared cache): packs the entry (the GPU run then only loads it) and reports the records.
    #[test]
    #[ignore = "tool: packs the prepared cache entry (D2R_PREPARED) from the installed game files"]
    fn prepare_object_entry() {
        d2r_assets::gamefiles::require();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for lit in [true, false] {
            let mut c = Catalogue { effects: BTreeMap::new() };
            // the start never waits for the shrine entry; the test ensures it first so that the
            // catalogue below loads it from the cache. Round 1319j: both entries hold one pack per bundle.
            let cache = prepared::Cache::from_env().unwrap().expect("prepared cache");
            let source = prepared::source_or(vec![repo.join(".local/extracted")]);
            for shrines in [false, true] {
                let prep = ObjectFxPrep { lit, shrines };
                let e = cache.ensure(&prep, source.as_ref()).unwrap();
                let packs = e.files.keys().filter(|n| n.starts_with("bundles/") && n.ends_with(".pack")).count();
                let loose = e.files.keys().filter(|n| n.starts_with("bundles/") && !n.ends_with(".pack")).count();
                let mib = e.files.values().map(|f| f.0).sum::<u64>() as f64 / 1048576.;
                println!("objfx_j {}: {} files ({packs} bundle packs, {loose} loose bundle files), {mib:.1} MiB", prep.kind(), e.files.len());
                if bundle_packs_enabled() {
                    assert_eq!(loose, 0, "{}", prep.kind());
                    // one pack per packed program (a refused one has none, a lit-refused one its `-unlit` pack)
                    assert!(packs > 0 && packs <= PROGRAMS.iter().filter(|p| prep.wants(p.1)).count(), "{}: {packs}", prep.kind());
                }
            }
            let lines = extend_catalogue(&mut c, &repo, lit);
            for l in &lines {
                println!("{l}");
            }
            // The round 1314/1315 programs and the round 1319h red portals must load; a round 1319 shrine program
            // may be refused by the packer or the renderer (one WITHHELD line each, counted here).
            for (source, key, _) in &PROGRAMS[..5] {
                println!("objfx lit {lit} {key}: loaded {}", c.effects.contains_key(*source));
            }
            for (source, ..) in &PROGRAMS[..5] {
                assert!(c.effects.contains_key(*source), "lit {lit} {source}: {lines:?}");
            }
            let loaded = PROGRAMS.iter().filter(|p| c.effects.contains_key(p.0)).count();
            println!("objfx lit {lit}: {loaded} of {} programs loaded, {} WITHHELD", PROGRAMS.len(), lines.iter().filter(|l| l.contains("WITHHELD")).count());
        }
    }
    /// CPU (installed game): layer names, renderer classes and alive counts of the object programs (round 1315
    /// torch sparks and Den shrine questions). Prints only; the verdict goes into the wiki.
    #[test]
    #[ignore = "lane probe: lists the installed object layers (prints only)"]
    fn probe_object_layers() {
        use d2r_particles::pvm::{asset::Model, EffectInstance, EffectProgram, InstanceConfig};
        use std::sync::Arc;
        let gf = d2r_assets::gamefiles::require();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        // Listing for the cave-glow / shrine search; matched small text files are copied to OBJECT_FX_PROBE_OUT.
        let out = std::env::var_os("OBJECT_FX_PROBE_OUT").map(PathBuf::from);
        let pats = ["magic_shrines", "denent", "lvlwarp", "light", "act1_caves_entrances/entrance01", "dataguide/data/files/objects", "dataguide/data/files/shrines", "act1/caves/cave.dt1"];
        for m in ["data/hd/objects/shrines_other/magic_shrines_caves_act_1/model/special1.model", "data/hd/objects/shrines_other/magic_shrines_caves_act_1/model/torso.model"] {
            println!("probe contains {m}: {}", gf.contains(m));
        }
        for path in gf.paths() {
            let l = path.to_ascii_lowercase();
            if !pats.iter().any(|p| l.contains(p)) || l.ends_with(".texture") || l.contains("/sounds/") || l.contains("/shaders/") || l.contains("/ui/") {
                continue;
            }
            println!("probe path {path}");
            if let Some(o) = &out
                && (l.ends_with(".json") || l.ends_with(".txt") || l.ends_with(".js") || l.ends_with("caves_entrances/entrance01_lod0.model") || l.ends_with("caves_entrances/entrance01_denent2_lod0.model") || l.ends_with(".ds1") || l.ends_with("cave.dt1"))
                && let Ok(b) = gf.read(path)
            {
                let dst = o.join(l.replace('/', "__"));
                let _ = std::fs::write(dst, b);
            }
        }
        let files = [
            "data/hd/vfx/particles/objects/braziers/tiki_torch_1/vfx_tikitorch1_opened.particles",
            "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_newstuff.particles",
            "data/hd/vfx/particles/objects/shrines_other/magic_shrines_caves_act_1/vfx_act1_magic_shrines_caves_act_1.particles",
        ];
        for f in files {
            let bytes = match d2r_assets::gamefiles::read_under(&repo.join(".local/extracted"), f) {
                Ok(b) => b,
                Err(e) => {
                    println!("probe {f}: read {e}");
                    continue;
                }
            };
            let model = Model::read(&bytes).unwrap();
            let program = match EffectProgram::bind(&bytes) {
                Ok(p) => Arc::new(p),
                Err(e) => {
                    println!("probe {f}: bind {:?}", e.0);
                    continue;
                }
            };
            println!("probe {f}: {} layers, unresolved {:?}, stubs {:?}", program.layers.len(), program.unresolved_functions, program.reference_stubs);
            let states: &[Option<i32>] = if f.contains("shrine") { &[Some(0), Some(1), Some(2)] } else { &[] };
            for &state in states {
                let cfg = InstanceConfig { allow_reference_stubs: true, object_state: state, ..Default::default() };
                let mut inst = match EffectInstance::new(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        println!("probe   state {state:?}: instance {:?}", e.0);
                        continue;
                    }
                };
                let n = inst.layer_count();
                let (mut max, mut sum) = (vec![0usize; n], vec![0usize; n]);
                let mut err = None;
                for _ in 0..600 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        err = Some(e.0);
                        break;
                    }
                    for l in 0..n {
                        let a = inst.alive(l);
                        max[l] = max[l].max(a);
                        sum[l] += a;
                    }
                }
                println!("probe   state {state:?} err {err:?}");
                for (l, lp) in program.layers.iter().enumerate() {
                    let name = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default();
                    let classes: Vec<String> = lp.renderers.iter().map(|r| format!("{:?}", r.class)).collect();
                    println!("probe     layer {l} {name:?} renderers {classes:?} max {} mean {:.1}", max.get(l).copied().unwrap_or(0), sum.get(l).copied().unwrap_or(0) as f64 / 600.0);
                }
            }
        }
    }
    /// CPU (installed game): round 1319h. The object programs the pack still refuses, and the two the round 1319h
    /// host packs, simulated under that host rule (`cast::new_instance`) at `__a_ObjectState` 0 to 3 for 1800
    /// frames (30 s at 60 Hz). Prints every layer name once and the live layers per state (`probe_h` lines).
    /// Verifies Batch 19 env switches and `ObjectHost` `0 -> 1` state transition hook.
    #[test]
    fn object_effect_switches_and_host_state_transition() {
        use crate::prepared::packaging::EffectSimulation;
        assert!(object_transition_enabled());
        assert!(standard_mesh_albedo_on());
        let prep_base = ObjectFxPrep { lit: true, shrines: false };
        let prep_shrine = ObjectFxPrep { lit: true, shrines: true };
        // Base pack version includes the Chronicle town portal and Act I-V quest setpiece effects.
        assert_eq!(prep_base.version(), 30);
        assert_eq!(prep_shrine.version(), 11);
        let host = ObjectHost {
            sim: d2r_particles::pvm::InstanceConfig { object_state: Some(0), ..Default::default() },
            update_context: false,
            transition_to: Some(1),
        };
        assert!(host.label().contains("transition Some(1)"));
        assert!(host.reseeded(42).is_some());
    }
    #[test]
    #[ignore]
    fn probe_host_programs() {
        use d2r_particles::pvm::{asset::Model, EffectProgram, InstanceConfig};
        use std::sync::Arc;
        let gf = d2r_assets::gamefiles::require();
        let keys = ["1319holyshrineact1", "1319innerhellmagicshrine2", "1319outershrinehell2", "1319shrinewildernessexp1", "1319shrinemagicsewer2", "1319snakewomanshrine", "1319shrinetemplemagic2"];
        for &(f, key, pack_state) in PROGRAMS.iter().filter(|p| keys.contains(&p.1)) {
            let bytes = gf.read(f).unwrap();
            let model = Model::read(&bytes).unwrap();
            let program = match EffectProgram::bind(&bytes) {
                Ok(p) => Arc::new(p),
                Err(e) => {
                    println!("probe_h {key}: bind {:?}", e.0);
                    continue;
                }
            };
            let names: Vec<String> = program
                .layers
                .iter()
                .map(|lp| model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default())
                .collect();
            println!("probe_h {key} (pack state {pack_state}): {} layers {names:?}; host {:?}, stubs {:?}", names.len(), program.probe_host_functions, program.reference_stubs);
            for state in 0..4 {
                let cfg = InstanceConfig { object_state: Some(state), owner_q: Some(PACK_Q), ..Default::default() };
                let mut inst = match crate::map_particles::cast::new_instance(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        println!("probe_h {key} s{state}: instance {:?}", e.0);
                        continue;
                    }
                };
                let mut max = vec![0usize; names.len()];
                let mut first = vec![None::<usize>; names.len()];
                let mut err = None;
                for frame in 0..1800 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        err = Some(e.0);
                        break;
                    }
                    for (l, m) in max.iter_mut().enumerate() {
                        let a = inst.alive(l);
                        if a > 0 && first[l].is_none() {
                            first[l] = Some(frame);
                        }
                        *m = (*m).max(a);
                    }
                }
                let live: Vec<String> = (0..names.len()).filter(|l| max[*l] > 0).map(|l| format!("{l}:{}:{}@{}", names[l], max[l], first[l].unwrap_or(0))).collect();
                println!("probe_h {key} s{state}: {} live {live:?} err {err:?}", live.len());
            }
        }
    }
    /// CPU (installed game): round 1319 shrine census. Every HD object definition under `shrines*` or with a
    /// `shrine` name: its VFX programs, and per program the live particles per `__a_ObjectState` 0, 1 and 2 (600
    /// frames at 60 Hz). Prints `probe_s` lines only; the pack states go into `PROGRAMS` from this table.
    #[test]
    #[ignore]
    fn probe_shrine_programs() {
        use d2r_particles::pvm::{asset::Model, EffectInstance, EffectProgram, InstanceConfig};
        use std::sync::Arc;
        let gf = d2r_assets::gamefiles::require();
        let defs: Vec<String> = gf
            .paths()
            .filter(|p| {
                let l = p.to_ascii_lowercase();
                l.starts_with("data/hd/objects/") && l.ends_with(".json") && l.matches('/').count() == 4 && (l.contains("shrine") || (l.starts_with("data/hd/objects/vfx_only/") && l.contains("portal")))
            })
            .map(str::to_owned)
            .collect();
        println!("probe_s definitions {}", defs.len());
        let mut programs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for d in &defs {
            let v: Value = match gf.read(d).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())) {
                Ok(v) => v,
                Err(e) => {
                    println!("probe_s def {d}: read {e}");
                    continue;
                }
            };
            let (_, vfx) = definition_vfx(&v);
            let files: Vec<String> = vfx.iter().map(|x| format!("{}@{}", x.filename.to_ascii_lowercase(), x.entity)).collect();
            println!("probe_s def {d}: vfx {files:?}");
            for x in vfx {
                programs.entry(x.filename.to_ascii_lowercase()).or_default().push(d.clone());
            }
        }
        let packed: Vec<&str> = PROGRAMS.iter().map(|p| p.0).collect();
        for (f, users) in &programs {
            let bytes = match gf.read(f) {
                Ok(b) => b,
                Err(e) => {
                    println!("probe_s prog {f}: read {e} (users {})", users.len());
                    continue;
                }
            };
            let model = match Model::read(&bytes) {
                Ok(m) => m,
                Err(e) => {
                    println!("probe_s prog {f}: model {e:?}");
                    continue;
                }
            };
            let program = match EffectProgram::bind(&bytes) {
                Ok(p) => Arc::new(p),
                Err(e) => {
                    println!("probe_s prog {f}: bind {:?}", e.0);
                    continue;
                }
            };
            let mut per_state = vec![];
            for state in [0, 1, 2] {
                let cfg = InstanceConfig { allow_reference_stubs: true, object_state: Some(state), ..Default::default() };
                let mut inst = match EffectInstance::new(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        per_state.push(format!("s{state}: instance {:?}", e.0));
                        continue;
                    }
                };
                let n = inst.layer_count();
                let mut max = vec![0usize; n];
                let mut err = None;
                for _ in 0..600 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        err = Some(e.0);
                        break;
                    }
                    for (l, m) in max.iter_mut().enumerate() {
                        *m = (*m).max(inst.alive(l));
                    }
                }
                let live: Vec<String> = program
                    .layers
                    .iter()
                    .enumerate()
                    .filter(|(l, _)| max.get(*l).is_some_and(|m| *m > 0))
                    .map(|(l, lp)| {
                        let name = model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default();
                        format!("{name}:{}", max[l])
                    })
                    .collect();
                per_state.push(format!("s{state}: {} live layers {live:?} err {err:?}", live.len()));
            }
            println!(
                "probe_s prog {f}: {} layers, unresolved {:?}, packed {}, users {}: {}",
                program.layers.len(),
                program.unresolved_functions,
                packed.iter().any(|p| p.eq_ignore_ascii_case(f)),
                users.len(),
                per_state.join(" | ")
            );
        }
    }
    /// CPU (installed game): round 1315 hover-highlight search over every HD preset: the component types in use, and
    /// every non-empty `specialTiles`. Prints only.
    #[test]
    #[ignore]
    fn probe_hd_cave_paths() {
        let gf = d2r_assets::gamefiles::require();
        let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
        for path in gf.paths() {
            let l = path.to_ascii_lowercase();
            if l.starts_with("data/hd/") && (l.contains("act1/caves") || l.contains("act1_caves") || l.contains("warp") || l.contains("_lit") || l.contains("highlight")) {
                let d = l.rsplit_once('/').map(|x| x.0).unwrap_or("").to_owned();
                *dirs.entry(d).or_default() += 1;
                if l.starts_with("data/hd/vfx/particles/env/") || l.starts_with("data/hd/env/vis/") || l.starts_with("data/hd/env/ibl/") {
                    println!("probe envfx {path}");
                }
                if l.contains("warp") || l.contains("_lit") || l.contains("highlight") || l.contains("entrance") {
                    println!("probe path {path}");
                }
            }
        }
        println!("probe dirs {dirs:#?}");
    }

    #[test]
    #[ignore]
    fn probe_preset_special_tiles() {
        let gf = d2r_assets::gamefiles::require();
        let mut types: BTreeMap<String, usize> = BTreeMap::new();
        let mut special = 0;
        let paths: Vec<String> = gf.paths().filter(|p| p.starts_with("data/hd/env/preset/") && p.ends_with(".json")).map(str::to_owned).collect();
        println!("probe presets {}", paths.len());
        for path in &paths {
            let Ok(b) = gf.read(path) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&b) else { continue };
            for e in v["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    *types.entry(c["type"].as_str().unwrap_or("?").to_owned()).or_default() += 1;
                    if c["type"] == "ChangeVisibilityOnDataEventComponent" {
                        let models: Vec<&str> = e["components"].as_array().into_iter().flatten().filter_map(|m| m["filename"].as_str()).collect();
                        println!("probe visevent {path} entity {} {c} models {models:?}", e["name"]);
                    }
                }
            }
            let st = &v["specialTiles"];
            if st.as_object().is_some_and(|o| !o.is_empty()) || st.as_array().is_some_and(|a| !a.is_empty()) {
                special += 1;
                if special <= 12 {
                    let t = st.to_string();
                    println!("probe special {path}: {}", &t[..t.len().min(900)]);
                }
            }
        }
        for path in gf.paths() {
            let l = path.to_ascii_lowercase();
            if l.starts_with("data/hd/env/special/") && (l.contains("cave") || l.contains("act1/caves") || l.contains("warp") || l.contains("denent")) {
                println!("probe specialpath {path}");
                if l.ends_with(".json") && let Ok(b) = gf.read(path) {
                    let t = String::from_utf8_lossy(&b);
                    println!("probe specialjson {path}: {}", &t[..t.len().min(1500)].replace('\n', " "));
                }
            }
        }
        let mut dirs: BTreeMap<String, usize> = BTreeMap::new();
        for path in gf.paths().filter(|p| p.starts_with("data/hd/env/special/")) {
            let d = path.rsplit_once('/').map(|x| x.0).unwrap_or("");
            *dirs.entry(d.to_owned()).or_default() += 1;
        }
        println!("probe special dirs {dirs:?}");
        for path in &paths {
            let Ok(b) = gf.read(path) else { continue };
            let t = String::from_utf8_lossy(&b);
            if t.to_ascii_lowercase().contains("caves\\\\cave.dt1") || t.contains("cave.dt1") {
                println!("probe cavedt1 {path}");
            }
        }
        println!("probe presets with specialTiles: {special}");
        println!("probe component types: {types:?}");
    }

    /// Round 1319f (CPU, ignored; needs D2R_GAME_FILES): the liquid shrine torso models load through the object layer
    /// loader with the clientportal HOOK in `map_actor::load_layers`: a group that lists no Standard maps
    /// (the health shrine's TerrainMaterial `pasted__terrainShape`) is refused alone and logged; the model loads.
    #[test]
    #[ignore = "installed game: enumerate and load the liquid shrine torso models"]
    fn liquid_shrine_layers() {
        let files = d2r_assets::gamefiles::require();
        // Direct CASC has a catalogue even with an empty disk cache.
        let mut models: Vec<_> = files.paths().filter(|path| {
            path.strip_prefix("data/hd/objects/shrines_healthmana/")
                .and_then(|tail| tail.strip_suffix("/model/torso_lod0.model"))
                .is_some_and(|name| !name.is_empty() && !name.contains('/'))
        }).collect();
        models.sort_unstable();
        let mut src = d2r_assets::source::ExtractedFolder::new(files.mirror()).unwrap();
        let mut failed = vec![];
        for &path in &models {
            let r = crate::map_actor::ModelInstances::load_layers(&mut src, &[path], &[], &Default::default(), &[]);
            println!("layers_f {path}: {}", match &r { Ok(_) => "loaded".to_string(), Err(e) => format!("REFUSED {e:?}") });
            if r.is_err() {
                failed.push(path);
            }
        }
        assert!(models.iter().any(|m| m.contains("/shrine_health/")), "health shrine model present");
        assert!(!failed.iter().any(|m| m.contains("/shrine_health/")), "health shrine model loads: {failed:?}");
    }

    /// Round 1319g (CPU, ignored; D2R_GAME_FILES + D2R_CASCLIB): the health shrine's well origin against its liquid
    /// origin, from the source transforms only. Prints `origin_g` lines: the torso part world (object at the plan
    /// origin, ground 0), the world AABB centre of each torso mesh, the VFX placement origin (camp rule), the local
    /// AABB of the program's water meshes and the program's position / scale attribute defaults per layer.
    #[test]
    #[ignore]
    fn liquid_origin() {
        use d2r_assets::source::AssetSource;
        let mut src = d2r_assets::casc::CascSource::locate().expect("installed CASC (D2R_CASCLIB)");
        let def_path = "data/hd/objects/shrines_healthmana/shrine_health.json";
        let def_bytes = src.read(def_path).unwrap().bytes().to_vec();
        let def = crate::object_pick::ObjectDefinition::parse(def_path, &def_bytes).unwrap();
        let root = crate::object_pick::root_world(&def, [0., 0.], 0.).unwrap();
        let parts = crate::object_pick::part_worlds(&def, &root).unwrap();
        let xf = |m: &[f32; 16], p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c]) };
        println!("origin_g root rotation {:?}; root world {:?}", def.root_rotation, root);
        let aabb = |verts: &[d2r_assets::model::Vertex], m: Option<&[f32; 16]>| -> ([f32; 3], [f32; 3]) {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for v in verts {
                let p = m.map_or(v.position, |m| xf(m, v.position));
                for c in 0..3 {
                    lo[c] = lo[c].min(p[c]);
                    hi[c] = hi[c].max(p[c]);
                }
            }
            (lo, hi)
        };
        let centre = |b: ([f32; 3], [f32; 3])| -> [f32; 3] { std::array::from_fn(|c| (b.0[c] + b.1[c]) * 0.5) };
        for (part, world) in def.parts.iter().zip(&parts) {
            println!("origin_g part {} position {:?} orientation {:?}; part world origin {:?}", part.model, part.position, part.orientation, xf(world, [0.; 3]));
            let lod0 = format!("{}_lod0.model", part.model.trim_end_matches(".model"));
            let bytes = src.read(&lod0).or_else(|_| src.read(&part.model)).unwrap().bytes().to_vec();
            let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(&bytes).unwrap()).unwrap();
            for m in &model.meshes {
                let local = aabb(&m.vertices, None);
                let world = aabb(&m.vertices, Some(world));
                println!("origin_g   mesh {}: local centre {:?} size {:?}; world centre {:?}", m.name, centre(local),
                    std::array::from_fn::<f32, 3, _>(|c| local.1[c] - local.0[c]), centre(world));
                if m.name == "shrine_healthShape" {
                    // Round 1319g (a): the well mouth. Vertices in the top bands of the mesh height; per band the centroid
                    // of the band's vertices and the XZ centre of their bounds (both effect-local = part-local here).
                    for frac in [0.98f32, 0.95, 0.9, 0.8] {
                        let cut = local.0[1] + frac * (local.1[1] - local.0[1]);
                        let top: Vec<[f32; 3]> = m.vertices.iter().map(|v| v.position).filter(|p| p[1] >= cut).collect();
                        let n = top.len().max(1) as f32;
                        let mean: [f32; 3] = std::array::from_fn(|c| top.iter().map(|p| p[c]).sum::<f32>() / n);
                        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
                        for p in &top {
                            for (i, c) in [0usize, 2].into_iter().enumerate() {
                                lo[i] = lo[i].min(p[c]);
                                hi[i] = hi[i].max(p[c]);
                            }
                        }
                        println!("origin_g   rim y >= {cut:.3} ({frac}): {} vertices, centroid {:?}, XZ bounds centre [{:.4}, {:.4}] size [{:.4}, {:.4}]",
                            top.len(), mean, (lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, hi[0] - lo[0], hi[1] - lo[1]);
                    }
                }
            }
        }
        let v: Value = serde_json::from_slice(&def_bytes).unwrap();
        let (q, vfx) = definition_vfx(&v);
        for p in placements(1, def_path, q, &vfx, [0., 0.], 0.) {
            println!("origin_g vfx {} {}: world origin {:?} (owner rotation {:?})", p.entity, p.filename, p.world[3], q);
        }
        for water in ["data/hd/vfx/meshes/objects/shrines_healthmana/vfx_shrine_health_water.model", "data/hd/vfx/meshes/objects/shrines_healthmana/vfx_shrine_mana_water.model"] {
            let lod0 = format!("{}_lod0.model", water.trim_end_matches(".model"));
            match src.read(water).or_else(|_| src.read(&lod0)) {
                Ok(b) => {
                    let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap()).unwrap();
                    for m in &model.meshes {
                        let local = aabb(&m.vertices, None);
                        println!("origin_g water {water} (or _lod0) mesh {}: local min {:?} max {:?} centre {:?}; vertex scale {}", m.name, local.0, local.1, centre(local), m.vertex_scale);
                    }
                }
                Err(e) => println!("origin_g water {water}: read {e:?}"),
            }
        }
        // Item 4 (VfxVariantComponent): the VFX components of every vfx_only portal definition (objects.json order =
        // objects.txt record: 59 town_portal, 60 portal_permanent, 189, 321, 377, 565, 566).
        for key in ["town_portal", "portal_permanent", "cain_portal", "permanent_portal_2", "guild_portal", "really_the_last_portal", "not_kidding_last_portal"] {
            let path = format!("data/hd/objects/vfx_only/{key}.json");
            let v: Value = match src.read(&path).map(|b| serde_json::from_slice::<Value>(b.bytes())) {
                Ok(Ok(v)) => v,
                other => {
                    println!("portal_g {path}: {:?}", other.err());
                    continue;
                }
            };
            for e in v["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    if c["type"].as_str().is_some_and(|t| t.contains("Vfx") || t.contains("Variant") || t == "UnitRootComponent") {
                        println!("portal_g {key} entity {} {}", e["name"], c);
                    }
                }
            }
        }
        let prog = "data/hd/vfx/particles/objects/shrines_healthmana/shrine_health/vfx_shrine_health.particles";
        let bytes = src.read(prog).unwrap().bytes().to_vec();
        let program = d2r_particles::pvm::EffectProgram::bind(&bytes).map_err(|e| e.0).unwrap();
        for (l, layer) in program.layers.iter().enumerate() {
            for (name, w) in &layer.attribute_defaults {
                let n = name.to_ascii_lowercase();
                if n.contains("position") || n.contains("offset") || n.contains("scale") || n.contains("objectstate") {
                    println!("origin_g layer {l} {} attr {name} = {:?}", layer.source_uid, w.map(f32::from_bits));
                }
            }
        }
    }
    /// (CPU, ignored, D2R_GAME_FILES): the tall rock shrine's candle flames against its
    /// candle meshes, from the source transforms only. For each listed shrine definition: the world AABB of every
    /// model mesh (object at the plan origin, the host's applied root), the VFX placement origin and the world
    /// spread of the simulated particles (placement origin + particle position, pack instance rule, owner rotation
    /// = the stored override) per layer over 600 frames at the pack state.
    /// horn shrine light (drharro, CPU, ignored; `D2R_HORNDUMP` = output folder): every installed file whose
    /// path names the horn shrine or a candle, plus objects.txt and objects.json, copied out for reading.
    #[test]
    #[ignore]
    fn horn_shrine_files() {
        use d2r_assets::source::AssetSource;
        let out = PathBuf::from(std::env::var("D2R_HORNDUMP").expect("D2R_HORNDUMP"));
        std::fs::create_dir_all(&out).unwrap();
        let mut casc = d2r_assets::casc::CascSource::locate().expect("installed CASC");
        let list = casc.list().unwrap();
        let mut names = String::new();
        let mut want = vec!["data/global/excel/objects.txt".to_string(), "data/hd/objects/objects.json".to_string(),
            "data/global/excel/shrines.txt".to_string(), "data/global/excel/objmode.txt".to_string()];
        for e in &list {
            let l = e.path.to_ascii_lowercase().replace('\\', "/");
            if l.contains("horn_shrine") || l.contains("candle") || (l.contains("shrine") && l.ends_with(".json")) {
                names.push_str(&format!("{}\t{}\n", e.path, e.size));
                if !l.ends_with(".texture") && !l.ends_with(".model") && !l.ends_with(".flac") {
                    want.push(l.clone());
                }
            }
        }
        std::fs::write(out.join("names.txt"), names).unwrap();
        // `D2R_HORNDUMP_EXTRA`: `|`-separated further paths; a `.model` path also prints its meshes (local
        // bounds, material groups).
        let extra: Vec<String> = std::env::var("D2R_HORNDUMP_EXTRA").unwrap_or_default().split('|').map(str::trim).filter(|p| !p.is_empty()).map(str::to_ascii_lowercase).collect();
        want.extend(extra);
        for w in want {
            match casc.read(&w) {
                Ok(b) => {
                    std::fs::write(out.join(w.replace('/', "__")), b.bytes()).unwrap();
                    if w.ends_with(".model") {
                        match d2r_assets::gr2::Reader::new(b.bytes()).and_then(|mut r| d2r_assets::model::read_model(&mut r)) {
                            Ok(model) => {
                                for m in &model.meshes {
                                    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                                    for v in &m.vertices {
                                        for c in 0..3 {
                                            lo[c] = lo[c].min(v.position[c]);
                                            hi[c] = hi[c].max(v.position[c]);
                                        }
                                    }
                                    println!("hornmodel {w} mesh {} ({} vertices, layer {}): local min {lo:?} max {hi:?}", m.name, m.vertices.len(), m.render_layer);
                                    for g in &m.groups {
                                        println!("hornmodel {w}   group material {} indices {}: {:?}", g.material, g.index_count, g.texture_maps);
                                    }
                                }
                            }
                            Err(e) => println!("hornmodel {w}: {e:?}"),
                        }
                    }
                }
                Err(e) => println!("horndump {w}: {e:?}"),
            }
        }
    }

    /// The whole authored object graph of each `.particles` in
    /// `D2R_PKFX_DUMP` (`|`-separated), one line per object field, into `<D2R_HORNDUMP>/<name>.graph.txt`; then
    /// the bound layers (name, renderer classes, kicked events, event externals) and the routes, and per
    /// `__a_ObjectState` 0..3 the live count of every layer at 1, 5, 10 and 30 s.
    #[test]
    #[ignore]
    fn pkfx_graph() {
        use d2r_particles::pvm::{asset::Model, EffectProgram, InstanceConfig};
        use std::fmt::Write as _;
        use std::sync::Arc;
        let gf = d2r_assets::gamefiles::require();
        let out = PathBuf::from(std::env::var("D2R_HORNDUMP").expect("D2R_HORNDUMP"));
        std::fs::create_dir_all(&out).unwrap();
        for f in std::env::var("D2R_PKFX_DUMP").unwrap_or_default().split('|').map(str::trim).filter(|p| !p.is_empty()) {
            let bytes = gf.read(f).unwrap();
            let model = Model::read(&bytes).unwrap();
            let mut t = String::new();
            for o in &model.objects {
                let _ = writeln!(t, "#{} {}", o.uid, o.kind);
                for fl in &o.fields {
                    let v = if !fl.string.is_empty() {
                        format!("{:?}", fl.string)
                    } else if !fl.strings.is_empty() {
                        format!("{:?}", fl.strings)
                    } else {
                        let b = &fl.bytes;
                        match fl.kind {
                            "float" | "float2" | "float3" | "float4" => format!("{:?}", b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>()),
                            "bool" => format!("{:?}", b.first()),
                            "link" | "uint" | "int" | "int2" | "int3" | "int4" | "uint2" | "uint3" | "uint4" => format!("{:?}", b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect::<Vec<_>>()),
                            "link[]" | "uint[]" | "int[]" => format!("{:?}", o.uints(fl.name)),
                            "float[]" => format!("{:?}", o.floats(fl.name)),
                            _ => format!("<{} bytes>", b.len()),
                        }
                    };
                    let _ = writeln!(t, "  {}: {} = {}", fl.name, fl.kind, &v[..v.len().min(400)]);
                }
            }
            let stem = Path::new(f).file_stem().unwrap().to_string_lossy().to_string();
            std::fs::write(out.join(format!("{stem}.graph.txt")), &t).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let names: Vec<String> = program.layers.iter()
                .map(|lp| model.objects.iter().find(|o| o.uid_is(&lp.source_uid)).map(|o| o.string("LayerName").to_owned()).unwrap_or_default())
                .collect();
            for (i, lp) in program.layers.iter().enumerate() {
                println!("pkfxgraph {stem} layer {i} {:?} uid {}: renderers {:?}, kicked {:?}, externals {:?}", names[i], lp.source_uid,
                    lp.renderers.iter().map(|r| r.class).collect::<Vec<_>>(), lp.kicked_events.iter().map(|k| k.channel.clone()).collect::<Vec<_>>(), lp.event_externals);
            }
            for r in &program.routes {
                println!("pkfxgraph {stem} route {} -> layer {} (global event {})", r.channel, r.target, r.global_event);
            }
            for state in 0..4 {
                let cfg = InstanceConfig { object_state: Some(state), owner_q: Some(PACK_Q), ..Default::default() };
                let mut inst = match crate::map_particles::cast::new_instance(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        println!("pkfxgraph {stem} s{state}: instance {:?}", e.0);
                        continue;
                    }
                };
                for frame in 1..=1800 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        println!("pkfxgraph {stem} s{state}: tick {:?}", e.0);
                        break;
                    }
                    if [60, 300, 600, 1800].contains(&frame) {
                        let live: Vec<String> = (0..names.len()).filter(|&l| inst.alive(l) > 0).map(|l| format!("{l}:{}", inst.alive(l))).collect();
                        println!("pkfxgraph {stem} s{state} t{}s live {live:?}", frame / 60);
                    }
                }
            }
        }
    }

    /// Every installed `.json` / `.txt` / `.particles` file containing one of the
    /// `|`-separated needles of `D2R_CASCGREP` (case-insensitive); prints path and the line around each hit.
    #[test]
    #[ignore]
    fn casc_grep() {
        use d2r_assets::source::AssetSource;
        let needles: Vec<String> = std::env::var("D2R_CASCGREP").expect("D2R_CASCGREP").split('|').map(|n| n.to_ascii_lowercase()).collect();
        let mut casc = d2r_assets::casc::CascSource::locate().expect("installed CASC");
        let list = casc.list().unwrap();
        let mut scanned = 0;
        for e in &list {
            let l = e.path.to_ascii_lowercase().replace('\\', "/");
            if !(l.ends_with(".json") || l.ends_with(".txt") || l.ends_with(".particles")) || e.size > 8_000_000 {
                continue;
            }
            let Ok(b) = casc.read(&l) else { continue };
            scanned += 1;
            let t = String::from_utf8_lossy(b.bytes()).to_ascii_lowercase();
            for n in &needles {
                let mut from = 0;
                let mut hits = 0;
                while let Some(i) = t[from..].find(n.as_str()) {
                    let at = from + i;
                    let (lo, hi) = (at.saturating_sub(160), (at + n.len() + 160).min(t.len()));
                    println!("cascgrep {l} [{n}] {}", String::from_utf8_lossy(&t.as_bytes()[lo..hi]).replace('\n', " "));
                    from = at + n.len();
                    hits += 1;
                    if hits >= 4 { break; }
                }
            }
        }
        println!("cascgrep scanned {scanned} files");
    }

    #[test]
    #[ignore]
    fn candles() {
        use d2r_particles::pvm::{EffectProgram, InstanceConfig};
        use std::sync::Arc;
        use d2r_assets::source::AssetSource;
        let mut casc = d2r_assets::casc::CascSource::locate().expect("installed CASC");
        let mut read = |path: &str| -> Result<Vec<u8>, String> { casc.read(path).map(|b| b.bytes().to_vec()).map_err(|e| format!("{e:?}")) };
        for def_path in ["data/hd/objects/shrines_other/holy_shrine_act_1.json", "data/hd/objects/shrines_other/horn_shrine.json"] {
            let def_bytes = read(def_path).unwrap();
            let def = crate::object_pick::ObjectDefinition::parse(def_path, &def_bytes).unwrap();
            let root = crate::object_pick::root_world(&def, [0., 0.], 0.).unwrap();
            let parts = crate::object_pick::part_worlds(&def, &root).unwrap();
            let xf = |m: &[f32; 16], p: [f32; 3]| -> [f32; 3] { std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c]) };
            println!("candles {def_path}: root rotation {:?}", def.root_rotation);
            if let Ok(raw) = serde_json::from_slice::<Value>(&def_bytes) {
                for e in raw["entities"].as_array().into_iter().flatten() {
                    let types: Vec<String> = e["components"].as_array().into_iter().flatten()
                        .map(|c| format!("{}{}", c["type"].as_str().unwrap_or("?"), c["filename"].as_str().map(|f| format!("({f})")).unwrap_or_default()))
                        .collect();
                    println!("candles   entity {} {types:?}", e["name"].as_str().unwrap_or("?"));
                }
            }
            for (part, world) in def.parts.iter().zip(&parts) {
                let lod0 = format!("{}_lod0.model", part.model.trim_end_matches(".model"));
                let Ok(bytes) = read(&lod0).or_else(|_| read(&part.model)) else {
                    println!("candles   part {} not installed", part.model);
                    continue;
                };
                let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(&bytes).unwrap()).unwrap();
                println!("candles   part {} position {:?} orientation {:?}", part.model, part.position, part.orientation);
                for m in &model.meshes {
                    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                    for v in &m.vertices {
                        let p = xf(world, v.position);
                        for c in 0..3 {
                            lo[c] = lo[c].min(p[c]);
                            hi[c] = hi[c].max(p[c]);
                        }
                    }
                    println!("candles     mesh {} ({} vertices): world min {lo:?} max {hi:?}", m.name, m.vertices.len());
                    // The material groups of the mesh.
                    for g in &m.groups {
                        let maps = format!("{:?}", g.texture_maps);
                        println!("candles       group material {} indices {}: {}", g.material, g.index_count, &maps);
                    }
                }
            }
            let v: Value = serde_json::from_slice(&def_bytes).unwrap();
            let (q, vfx) = definition_vfx(&v);
            for p in placements(1, def_path, q, &vfx, [0., 0.], 0.) {
                let origin = [p.world[3][0] as f32, p.world[3][1] as f32, p.world[3][2] as f32];
                println!("candles   vfx {} {}: origin {origin:?} owner rotation {q:?}", p.entity, p.filename);
                let Some(&(_, _, state)) = PROGRAMS.iter().find(|e| e.0.eq_ignore_ascii_case(&p.filename)) else {
                    println!("candles   program not packed");
                    continue;
                };
                let bytes = read(&p.filename).unwrap();
                let program = Arc::new(EffectProgram::bind(&bytes).map_err(|e| e.0).unwrap());
                let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
                let qf = [q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32];
                for owner_q in [qf, [0., 0., 0., 1.]] {
                    let cfg = InstanceConfig { object_state: Some(state), owner_q: Some(owner_q), ..Default::default() };
                    let mut inst = crate::map_particles::cast::new_instance(program.clone(), cfg).unwrap();
                    let mut spread: BTreeMap<(usize, String), ([f32; 3], [f32; 3], usize)> = BTreeMap::new();
                    for frame in 0..600u64 {
                        inst.tick_frame(1.0 / 60.0).unwrap();
                        if frame % 30 != 29 {
                            continue;
                        }
                        let j: Value = serde_json::from_str(&inst.frame_json(&plans, frame, 0)).unwrap();
                        for (li, layer) in j["layers"].as_array().unwrap().iter().enumerate() {
                            for part in layer["particles"].as_array().unwrap() {
                                if frame == 29 && owner_q == qf && std::env::var("CANDLES_INPUTS").is_ok() {
                                    let names: Vec<String> = part["inputs"].as_array().unwrap().iter().map(|i| format!("{}/{}/{}", i["name"], i["semantic"], i["components"])).collect();
                                    println!("candles     layer {li} {} inputs {names:?}", layer["sourceUid"]);
                                }
                                for inp in part["inputs"].as_array().unwrap() {
                                    let name = inp["name"].as_str().unwrap_or("");
                                    // The unnamed semantic 0 input with 3 components is the particle position.
                                    if !(name.to_ascii_lowercase().contains("position") || inp["semantic"].as_u64() == Some(0)) || inp["components"].as_u64().unwrap_or(0) < 3 {
                                        continue;
                                    }
                                    let w: Vec<f32> = inp["words"].as_array().unwrap().iter().take(3).map(|x| f32::from_bits(x.as_u64().unwrap() as u32)).collect();
                                    let e = spread.entry((li, name.to_string())).or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], 0));
                                    for c in 0..3 {
                                        e.0[c] = e.0[c].min(origin[c] + w[c]);
                                        e.1[c] = e.1[c].max(origin[c] + w[c]);
                                    }
                                    e.2 += 1;
                                }
                            }
                        }
                    }
                    for ((li, name), (lo, hi, n)) in &spread {
                        println!("candles     owner {owner_q:?} state {state} layer {li} {name}: {n} samples, world min {lo:?} max {hi:?}");
                    }
                }
            }
        }
    }
    /// (CPU, ignored, installed CASC): the shrine overlays of overlay.txt (57..68, folder
    /// `common`): each HD OverlayDefinition's entities, transforms and VFX, and per program the live layers over
    /// 600 frames under the cast instance rule (identity owner).
    #[test]
    #[ignore]
    fn shrine_overlays() {
        use d2r_assets::source::AssetSource;
        use d2r_particles::pvm::{EffectProgram, InstanceConfig};
        use std::sync::Arc;
        let mut casc = d2r_assets::casc::CascSource::locate().expect("installed CASC");
        for name in ["shrine_shimmer00", "shrine_shimmer01", "shrine_armor", "shrine_combat", "shrine_resist_lightning", "shrine_resist_fire",
            "shrine_resist_cold", "shrine_resist_poison", "shrine_skill", "shrine_mana_regen", "shrine_stamina", "shrine_experience"] {
            let path = format!("data/hd/overlays/common/{name}.json");
            let v: Value = match casc.read(&path).map(|b| serde_json::from_slice::<Value>(b.bytes())) {
                Ok(Ok(v)) => v,
                other => {
                    println!("shrineov {path}: {:?}", other.err());
                    continue;
                }
            };
            println!("shrineov {path}: type {} dependencies {}", v["type"], v["dependencies"]);
            let mut programs = vec![];
            for e in v["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    println!("shrineov   entity {} component {}", e["name"], c);
                    if c["type"] == "VfxDefinitionComponent" && let Some(f) = c["filename"].as_str().filter(|f| !f.is_empty()) {
                        programs.push(f.to_string());
                    }
                }
            }
            for f in programs {
                let bytes = match casc.read(&f) {
                    Ok(b) => b.bytes().to_vec(),
                    Err(e) => {
                        println!("shrineov   program {f}: read {e:?}");
                        continue;
                    }
                };
                let program = match EffectProgram::bind(&bytes) {
                    Ok(p) => Arc::new(p),
                    Err(e) => {
                        println!("shrineov   program {f}: bind {:?}", e.0);
                        continue;
                    }
                };
                let cfg = InstanceConfig { owner_q: Some([0., 0., 0., 1.]), ..Default::default() };
                let mut inst = match crate::map_particles::cast::new_instance(program.clone(), cfg) {
                    Ok(i) => i,
                    Err(e) => {
                        println!("shrineov   program {f}: instance {:?}", e.0);
                        continue;
                    }
                };
                let n = program.layers.len();
                let (mut max, mut last, mut err) = (vec![0usize; n], vec![0usize; n], None);
                for _ in 0..600 {
                    if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                        err = Some(e.0);
                        break;
                    }
                    for l in 0..n {
                        last[l] = inst.alive(l);
                        max[l] = max[l].max(last[l]);
                    }
                }
                println!("shrineov   program {f}: {n} layers, max alive {max:?}, alive at 600 {last:?}, host {:?}, error {err:?}", program.probe_host_functions);
            }
        }
    }

    /// Fixing one object class's facing/root rotation
    /// must NEVER rotate another class. Verifies together:
    /// 1. `vfx_only` portals (`town_portal.json`, `portal_permanent.json`): preserve +45 deg Y `rotationOverride`
    ///    so the portal oval faces the isometric camera (no real 3D `.model` mesh in CASC).
    /// 2. Real-model `doNotInheritRotation: false` objects (shrine `holy_shrine_act_1.json`, Bank `bank.json`):
    ///    cancel to identity so VFX aligns with the 3D `.model` root in `object_pick`.
    /// 3. `doNotInheritRotation: true` objects (e.g. `hell_brazier_2.json`, River Knight Statues) and
    ///    NPC/monster `UnitRootComponent` with `doNotInheritRotation: true` (Hadriel `malachai.json`):
    ///    preserve their authored `rotationOverride`.
    #[test]
    fn portal_hadriel_shrine_statue_facing_regression() {
        let q45 = [0.0f64, 0.3826834, 0.0, 0.9238795];
        let q_statue = [0.0f64, -0.3826834, 0.0, 0.9238795];
        let q_hadriel = [0.0f64, 0.7071068, 0.0, 0.7071068];
        let ident = [0.0f64, 0.0, 0.0, 1.0];

        // 1. Tristram red portal (`portal_permanent.json`) & Town Portal (`town_portal.json`): vfx_only -> keep +45 deg.
        let red_portal: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [
                    {"type": "UnitRootComponent", "doNotInheritRotation": false, "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}},
                    {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_NewStuff_NewRed.particles"}
                ]},
                {"name": "entity_torso", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/objects/vfx_only/portal_permanent/model/torso.model"}
                ]}
            ]
        });
        // Portals take the identity root unless `D2R_PORTAL_ROOT_RULE=0`.
        let q_portal = if portal_root_rule_on() { ident } else { q45 };
        let (q, vfx) = definition_vfx(&red_portal);
        assert_eq!(q, q_portal, "portal_permanent root (well 1208 portal rule)");
        assert_eq!(vfx.len(), 1);

        let town_portal: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [
                    {"type": "UnitRootComponent", "doNotInheritRotation": false, "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}},
                    {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_NewStuff.particles"}
                ]},
                {"name": "entity_head", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/objects/vfx_only/town_portal/model/head.model"}
                ]}
            ]
        });
        assert_eq!(definition_vfx(&town_portal).0, q_portal, "town_portal root (well 1208 portal rule)");
        // A non-portal vfx_only definition kept its stored rotation under the portal rule alone.
        let fire: Value = serde_json::json!({"entities": [{"name": "entity_root", "components": [
            {"type": "UnitRootComponent", "doNotInheritRotation": false, "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}},
            {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/vfx_only/fire_small/vfx_fire_small.particles"}
        ]}, {"name": "entity_torso", "components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/objects/vfx_only/fire_small/model/torso.model"}]}]});
        // And so does every other effect-only definition, unless `D2R_EFFECT_ROOT_RULE=0`.
        let q_effect = if effect_root_rule_on() { ident } else { q45 };
        assert_eq!(definition_vfx(&fire).0, q_effect, "non-portal vfx_only root (harro effect rule)");

        // 2. Shrine with real 3D `.model` mesh + `doNotInheritRotation: false` -> identity (matches 3D model root).
        let shrine: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [
                    {"type": "UnitRootComponent", "doNotInheritRotation": false, "rotationOverride": {"x": 0.0, "y": 0.3826834, "z": 0.0, "w": 0.9238795}},
                    {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/shrines_other/holy_shrine_act_1/vfx_holy_shrine_act_1.particles"}
                ]},
                {"name": "entity_torso", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/objects/shrines_other/holy_shrine_act_1/model/torso.model"}
                ]}
            ]
        });
        assert_eq!(definition_vfx(&shrine).0, ident, "real-model shrine with doNotInheritRotation=false must stay identity");
        assert_eq!(
            crate::object_pick::applied_root_rotation_rule(
                "data/hd/objects/shrines_other/holy_shrine_act_1.json",
                Some(false),
                q45.map(|v| v as f32),
            ),
            [0., 0., 0., 1.],
            "shrine 3D model root stays identity"
        );

        // 3. River Statue / `hell_brazier_2` (`doNotInheritRotation: true`) -> preserves stored rotationOverride.
        let statue: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [
                    {"type": "UnitRootComponent", "doNotInheritRotation": true, "rotationOverride": {"x": 0.0, "y": -0.3826834, "z": 0.0, "w": 0.9238795}},
                    {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/objects/braziers/hell_brazier_2/vfx_hellbrazier2_neutral.particles"}
                ]},
                {"name": "entity_torso", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/objects/braziers/hell_brazier_2/model/torso.model"}
                ]}
            ]
        });
        assert_eq!(definition_vfx(&statue).0, q_statue, "doNotInheritRotation=true object VFX must preserve stored rotation");
        assert_eq!(
            crate::object_pick::applied_root_rotation_rule(
                "data/hd/objects/braziers/hell_brazier_2.json",
                Some(true),
                q_statue.map(|v| v as f32),
            ),
            q_statue.map(|v| v as f32),
            "doNotInheritRotation=true 3D model root must preserve stored rotation"
        );

        // 4. Hadriel (`malachai.json`, `doNotInheritRotation: true`) -> preserves authored rotationOverride.
        let hadriel: Value = serde_json::json!({
            "entities": [
                {"name": "entity_root", "components": [
                    {"type": "UnitRootComponent", "doNotInheritRotation": true, "rotationOverride": {"x": 0.0, "y": 0.7071068, "z": 0.0, "w": 0.7071068}},
                    {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/character/npc/tyrael1/vfx_tyrael_wings.particles"}
                ]},
                {"name": "entity_torso", "components": [
                    {"type": "ModelDefinitionComponent", "filename": "data/hd/character/npc/malachai/torso.model"}
                ]}
            ]
        });
        assert_eq!(definition_vfx(&hadriel).0, q_hadriel, "Hadriel (doNotInheritRotation=true) must preserve rotationOverride");
    }

    #[test]
    fn object_fx_prep_params_track_soft_billboard_setting() {
        let prep = ObjectFxPrep { shrines: false, lit: true };
        let params = String::from_utf8(prep.params()).expect("utf-8 params");
        let expected = crate::map_particles::castapi::druid::soft_billboard_params();
        if expected.is_empty() {
            assert!(!params.contains("soft-billboard"), "unexpected soft-billboard tag: {params}");
        } else {
            assert!(params.contains(expected), "missing soft-billboard tag in params: {params}");
        }
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn town_portal_glow_billboard_selects_soft_shader_variant() {
        use crate::prepared::packaging::direct::{DirectSession, bind_direct_effect_in};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let session = DirectSession::shared(Path::new(".local/extracted")).expect("direct session");
        let spec = packaging::EffectSpec {
            key: "town-portal-soft-check".into(),
            source: "data/hd/vfx/particles/objects/vfx_only/town_portal/vfx_town_portal_NewStuff.particles".into(),
            frames: 1,
            sim: InstanceConfig {
                seed: SeedPolicy::Native { root_word: 0 },
                slot_rule: SlotRule::ReferenceAddsSlot,
                owner_q: Some(PACK_Q),
                object_state: Some(1),
                ..Default::default()
            },
            soft_ps: true,
            atlas_screen_aligned: false,
            lit: false,
            withhold_capsule_quads: false,
        };
        let hard_opt = packaging::PackOptions {
            soft_all_records: true,
            soft_billboards: false,
            painted_meshes: true,
            axial_quads: true,
            ..Default::default()
        };
        let soft_opt = packaging::PackOptions { soft_billboards: true, ..hard_opt.clone() };
        let hard = bind_direct_effect_in(&session, &spec, &hard_opt, None, "objfx").expect("hard bind");
        let soft = bind_direct_effect_in(&session, &spec, &soft_opt, None, "objfx").expect("soft bind");
        assert_eq!(hard.records.len(), soft.records.len(), "same record count");
        let mut changed_soft_billboards = 0usize;
        for (h, s) in hard.records.iter().zip(soft.records.iter()) {
            if s.files.contains_key("billboard-source.d12") && s.soft_distance().is_some() && h.ps.2 != s.ps.2 {
                changed_soft_billboards += 1;
            }
        }
        assert!(changed_soft_billboards > 0, "expected town portal soft billboard records to switch to SOFT_PARTICLES=1 PS");
    }

    #[test]
    fn lazy_bind_mode_and_eager_keys() {
        assert!(lazy_bind_mode(None));
        assert!(lazy_bind_mode(Some("")));
        assert!(lazy_bind_mode(Some("1")));
        assert!(!lazy_bind_mode(Some("0")));
        assert!(!lazy_bind_mode(Some(" 0 ")));
        for &(_, key, _) in &PROGRAMS[..5] {
            assert!(is_eager_object_key(key), "expected {key} to prebind eagerly");
        }
        assert!(!is_eager_object_key("1319shrinehealth"));
        assert!(!is_eager_object_key("1204wellfountain1"));
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn cairn_lightning_lazy_bind_simulates_live_frames() {
        use crate::map_particles::{Catalogue, ParticleOwner, ParticleStreamer};
        use crate::map_particles::native_particles::NativeConfig;
        use d2r_particles::pvm::SlotRule;
        let _ = d2r_assets::gamefiles::require();
        let root = Path::new(".");
        let mut streamer = ParticleStreamer::new(
            std::sync::Arc::new(Catalogue { effects: BTreeMap::new() }),
            BTreeMap::new(),
        )
        .expect("streamer");
        let cfg = NativeConfig {
            extracted: root.join(".local/extracted"),
            slot_rule: SlotRule::ReferenceAddsSlot,
            camera: [0.0, 40.0, 40.0],
            catch_up: 16,
        };
        streamer.attach_native(cfg).expect("attach native");
        let mut lines = Vec::new();
        for &(source, local) in &[(CAIRN_BOLT_FX, [0.0, 0.0, 0.0]), (CAIRN_GROUND_FX, [0.0, 4.0, 0.0])] {
            ensure_lazy_program(&mut streamer, Some(root), source, &mut lines);
            let vfx = [Vfx {
                entity: "test".into(),
                filename: source.into(),
                local,
                hard_kill: false,
            }];
            let p = placements(1, "cairnstones", [0., 0., 0., 1.], &vfx, [0.0, 0.0], 0.0).pop().unwrap();
            let serial = streamer
                .spawn_dynamic(&p, ParticleOwner { q: [0., 0., 0., 1.], state: 0 }, 0.0)
                .expect("spawn dynamic");
            let native = streamer.native.as_mut().expect("native");
            let mut max_live = 0usize;
            let mut live_frames = 0usize;
            for f in 0..75usize {
                if let Some(frames) = native.view_indexed(serial, f) {
                    let count = frames
                        .iter()
                        .filter(|(_, s)| matches!(s, crate::map_particles::live_particles::ParticleSource::Live { frame, .. } if frame.sample[304..308] != [0; 4]))
                        .count();
                    if count > 0 {
                        live_frames += 1;
                        max_live = max_live.max(count);
                    }
                }
            }
            let report = native.report();
            eprintln!("cairn lazy sim {source}: live_frames={live_frames}/75 max_live={max_live} errors={:?}", report.errors);
            assert!(report.errors.is_empty(), "{source} native errors: {:?}", report.errors);
            assert!(max_live > 0, "{source} produced zero live frames across 75 ticks");
            streamer.despawn_dynamic(serial);
        }
    }

    #[test]
    fn act4_and_act5_object_fx_adapters_and_burst_anchoring() {
        assert!(uses_default_mesh_adapter("data/hd/vfx/particles/objects/env_manmade/soul_stone_forge/vfx_soul_stone_forge.particles"));
        assert!(uses_default_mesh_adapter("data/hd/vfx/particles/missiles/soul_forge_shard/vfx_soul_forge_shard.particles"));
        assert!(uses_default_mesh_adapter("data/hd/vfx/particles/missiles/soul_forge_rising_soul/soul_forge_rising_soul.particles"));
        assert!(!uses_default_mesh_adapter("data/hd/vfx/particles/objects/env_manmade/diablo_seal_1/vfx_diabloe_seal_1.particles"));
        assert_eq!(HELLFORGE_OBJECT_STATES, [0, 1, 2, 3, 4]);
        assert!(PROGRAMS.iter().any(|&(p, k, _)| k == "evanyaburst" && p.ends_with("fx_anya_yet_again_burst.particles")));

        // Verify FreeAnya snapshots anya_yet_again position before removal and schedules the 1.533 s burst,
        // while WorldstoneShake never falls back to the hero anchor.
        with(|s| {
            s.supplied.clear();
            s.quest_bursts.clear();
        });
        supply(9001, Some(("data/hd/objects/env_organic/anya_yet_again.json", [42.0, -18.0])));
        trigger_free_anya();
        trigger_worldstone_shake();
        with(|s| {
            let anya = s.quest_bursts.iter().find(|b| b.tag == "free_anya").expect("free_anya burst");
            assert_eq!(anya.anchor_pos, Some([42.0, -18.0]));
            let burst = s.quest_bursts.iter().find(|b| b.tag == "free_anya_burst").expect("free_anya_burst");
            assert_eq!(burst.anchor_pos, Some([42.0, -18.0]));
            assert!((burst.delay_s - 1.533).abs() < 1e-6);
            let ws = s.quest_bursts.iter().find(|b| b.tag == "worldstone_shake").expect("worldstone_shake");
            assert!(!ws.use_hero_anchor, "Ancients core VFX must not anchor on the hero in Worldstone Chamber");
            s.supplied.clear();
            s.quest_bursts.clear();
        });
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_act4_act5_quest_object_programs_bind_and_tick() {
        use crate::map_particles::{Catalogue, ParticleOwner, ParticleStreamer};
        use crate::map_particles::native_particles::NativeConfig;
        use d2r_particles::pvm::SlotRule;
        let _ = d2r_assets::gamefiles::require();
        let root = Path::new(".");
        let mut streamer = ParticleStreamer::new(
            std::sync::Arc::new(Catalogue { effects: BTreeMap::new() }),
            BTreeMap::new(),
        )
        .expect("streamer");
        let cfg = NativeConfig {
            extracted: root.join(".local/extracted"),
            slot_rule: SlotRule::ReferenceAddsSlot,
            camera: [0.0, 40.0, 40.0],
            catch_up: 16,
        };
        streamer.attach_native(cfg).expect("attach native");
        let mut lines = Vec::new();
        let cases: &[(&str, u32)] = &[
            ("data/hd/vfx/particles/objects/env_manmade/soul_stone_forge/vfx_soul_stone_forge.particles", 3),
            ("data/hd/vfx/particles/missiles/soul_forge_shard/vfx_soul_forge_shard.particles", 0),
            ("data/hd/vfx/particles/missiles/soul_forge_rising_soul/soul_forge_rising_soul.particles", 0),
            ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_1/vfx_diabloe_seal_1.particles", 2),
            ("data/hd/vfx/particles/objects/env_manmade/diablo_seal_5/vfx_diabloe_seal_5.particles", 2),
            ("data/hd/vfx/particles/objects/env_pillars/ancients_altar/vfx_ancient_altar.particles", 0),
            ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_spawn.particles", 0),
            ("data/hd/vfx/particles/objects/env_organic/anya_yet_again/fx_anya_yet_again_burst.particles", 0),
            ("data/hd/vfx/particles/missiles/expansion_icecavequest_magic/vfx_expansion_icecavequest_magic.particles", 0),
            ("data/hd/vfx/particles/missiles/anyasteam_1/vfx_anyasteam_1.particles", 0),
            ("data/hd/vfx/particles/character/enemy/ancientbarb1/vfx_ancientbarb_ancientCore.particles", 0),
            ("data/hd/vfx/particles/objects/dummy/final_portal/final_portal.particles", 2),
        ];
        for &(source, state) in cases {
            ensure_lazy_program(&mut streamer, Some(root), source, &mut lines);
            assert!(
                streamer.catalogue.effects.contains_key(&source.to_ascii_lowercase())
                    || streamer.catalogue.effects.contains_key(source),
                "failed to lazy-bind {source}: {lines:?}"
            );
            let vfx = [Vfx {
                entity: "test".into(),
                filename: source.into(),
                local: [0.0; 3],
                hard_kill: false,
            }];
            let p = placements(2, "act45", [0., 0., 0., 1.], &vfx, [0.0, 0.0], 0.0).pop().unwrap();
            let serial = streamer
                .spawn_dynamic(&p, ParticleOwner { q: [0., 0., 0., 1.], state }, 0.0)
                .unwrap_or_else(|e| panic!("spawn_dynamic failed for {source}: {e}"));
            let native = streamer.native.as_mut().expect("native");
            for f in 0..30usize {
                let _ = native.view_indexed(serial, f);
            }
            let report = native.report();
            assert!(report.errors.is_empty(), "{source} native errors: {:?}", report.errors);
            streamer.despawn_dynamic(serial);
        }
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn horadric_staff_and_duriel_portal_dust_bind_and_simulate_cleanly() {
        use crate::map_particles::{Catalogue, ParticleOwner, ParticleStreamer};
        use crate::map_particles::native_particles::NativeConfig;
        use d2r_particles::pvm::SlotRule;
        let _ = d2r_assets::gamefiles::require();
        let root = Path::new(".");
        let mut streamer = ParticleStreamer::new(
            std::sync::Arc::new(Catalogue { effects: BTreeMap::new() }),
            BTreeMap::new(),
        )
        .expect("streamer");
        let cfg = NativeConfig {
            extracted: root.join(".local/extracted"),
            slot_rule: SlotRule::ReferenceAddsSlot,
            camera: [0.0, 40.0, 40.0],
            catch_up: 16,
        };
        streamer.attach_native(cfg).expect("attach native");
        let mut lines = Vec::new();

        // 1. Horadric Staff ritual VFX: verify Default_Mesh binds horadric_staff albedo and emits live samples.
        ensure_lazy_program(&mut streamer, Some(root), HORADRIC_STAFF_FX, &mut lines);
        let eff = streamer
            .catalogue
            .effects
            .get(HORADRIC_STAFF_FX)
            .expect("FX_horadric_staff must bind in direct objfx");
        assert!(
            eff.textures
                .iter()
                .any(|t| t.first().is_some_and(|p| p.to_string_lossy().to_ascii_lowercase().contains("weapon_horadric_staff_alb"))),
            "FX_horadric_staff Default_Mesh must bind weapon_horadric_staff_alb (textures: {:?})",
            eff.textures.iter().map(|t| t.first()).collect::<Vec<_>>()
        );
        let staff_vfx = [Vfx {
            entity: "horadric_staff".into(),
            filename: HORADRIC_STAFF_FX.into(),
            local: [0., 0., 0.],
            hard_kill: false,
        }];
        let p = placements(2, "horadric_staff", [0., 0., 0., 1.], &staff_vfx, [0.0, 0.0], 0.0).pop().unwrap();
        let serial = streamer
            .spawn_dynamic(&p, ParticleOwner { q: [0., 0., 0., 1.], state: 0 }, 0.0)
            .expect("spawn horadric staff");
        let native = streamer.native.as_mut().expect("native");
        let mut max_live = 0usize;
        for f in 0..960usize {
            if let Some(frames) = native.view_indexed(serial, f) {
                let count = frames
                    .iter()
                    .filter(|(_, s)| matches!(s, crate::map_particles::live_particles::ParticleSource::Live { frame, .. } if frame.sample[304..308] != [0; 4]))
                    .count();
                if f % 60 == 0 {
                    eprintln!("horadric_staff frame {f} ({:.1}s): live_records={count}", f as f64 / 60.0);
                }
                max_live = max_live.max(count);
            }
        }
        let report = native.report();
        assert!(report.errors.is_empty(), "FX_horadric_staff native errors: {:?}", report.errors);
        assert!(max_live > 0, "FX_horadric_staff must emit live particles/meshes");
        streamer.despawn_dynamic(serial);

        // 2. Duriel Portal Dust (rec 100): verify Operating (1) emits live dust particles with zero errors.
        ensure_lazy_program(&mut streamer, Some(root), DURIEL_PORTAL_DUST_FX, &mut lines);
        let dust_vfx = [Vfx {
            entity: "duriel_portal_dust".into(),
            filename: DURIEL_PORTAL_DUST_FX.into(),
            local: [0., 0., 0.],
            hard_kill: false,
        }];
        let dp = placements(3, "duriel_portal", [0., 0., 0., 1.], &dust_vfx, [0.0, 0.0], 0.0).pop().unwrap();
        let dserial = streamer
            .spawn_dynamic(&dp, ParticleOwner { q: [0., 0., 0., 1.], state: 1 }, 0.0)
            .expect("spawn duriel portal dust");
        let native = streamer.native.as_mut().expect("native");
        let mut dust_max = 0usize;
        for f in 0..90usize {
            if let Some(frames) = native.view_indexed(dserial, f) {
                let count = frames
                    .iter()
                    .filter(|(_, s)| matches!(s, crate::map_particles::live_particles::ParticleSource::Live { frame, .. } if frame.sample[304..308] != [0; 4]))
                    .count();
                dust_max = dust_max.max(count);
            }
        }
        let dreport = native.report();
        eprintln!("duriel_portal_dust state=1 max_live={dust_max} errors={:?}", dreport.errors);
        assert!(dreport.errors.is_empty(), "FX_DurielPortalDust native errors: {:?}", dreport.errors);
        assert!(dust_max > 0, "FX_DurielPortalDust must emit live dust particles in state 1");
        streamer.despawn_dynamic(dserial);
    }

    /// Installed-CASC shrine verification across candle flames, bone-attached brazier VFX,
    /// floating shrine type icons (`SHRINE_ICONS`), and player shrine buff state overlays (`states.txt` 128..=137).
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn shrine_candles_icons_and_bone_attachments_match_installed_assets() {
        use d2r_particles::pvm::{EffectProgram, InstanceConfig};
        use std::sync::Arc;
        let gf = d2r_assets::gamefiles::require();
        let root = Path::new(".");
        let xf = |m: &[f32; 16], p: [f32; 3]| -> [f32; 3] {
            std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c])
        };

        // 1. forest_altar (objects.txt 81): the tall dark rock shrine with 10 melted-wax candles.
        let fa_path = "data/hd/objects/env_stone/forest_altar.json";
        let fa_bytes = gf.read(fa_path).expect("forest_altar.json");
        let fa_def = crate::object_pick::ObjectDefinition::parse(fa_path, &fa_bytes).expect("parse forest_altar");
        let fa_root = crate::object_pick::root_world(&fa_def, [0., 0.], 0.).expect("forest_altar root");
        let fa_parts = crate::object_pick::part_worlds(&fa_def, &fa_root).expect("forest_altar parts");
        let fa_model_bytes = gf.read("data/hd/objects/env_stone/forest_altar/model/torso_lod0.model").expect("forest_altar torso");
        let fa_model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(&fa_model_bytes).unwrap()).unwrap();
        let (mut fa_min, mut fa_max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for mesh in &fa_model.meshes {
            for v in &mesh.vertices {
                let p = xf(&fa_parts[0], v.position);
                for c in 0..3 {
                    fa_min[c] = fa_min[c].min(p[c]);
                    fa_max[c] = fa_max[c].max(p[c]);
                }
            }
        }
        let fa_json: Value = serde_json::from_slice(&fa_bytes).unwrap();
        let (fa_q, fa_vfx) = resolve_definition_vfx(root, &fa_json);
        assert_eq!(fa_q, [0., 0., 0., 1.], "forest_altar root rotation must stay identity");
        assert_eq!(fa_vfx.len(), 1);
        let fa_prog_bytes = gf.read(&fa_vfx[0].filename).expect("vfx_forest_altar.particles");
        let fa_prog = Arc::new(EffectProgram::bind(&fa_prog_bytes).map_err(|e| e.0).unwrap());
        let fa_plans = d2r_particles::pvm::capture::plan(&fa_prog).unwrap();
        let mut fa_s0 = crate::map_particles::cast::new_instance(
            fa_prog.clone(),
            InstanceConfig { object_state: Some(0), owner_q: Some([0., 0., 0., 1.]), ..Default::default() },
        ).unwrap();
        for _ in 0..60 {
            fa_s0.tick_frame(1.0 / 60.0).unwrap();
        }
        let j0: Value = serde_json::from_str(&fa_s0.frame_json(&fa_plans, 59, 0)).unwrap();
        let flame_layers = [6usize, 8, 10, 12, 15, 17, 19, 21, 23, 25];
        let mut flame_positions = Vec::new();
        for &li in &flame_layers {
            assert!(fa_s0.alive(li) > 0, "forest_altar Neutral flame layer {li} must be live");
            let layer = &j0["layers"][li];
            let part = &layer["particles"][0];
            let pos = part["inputs"].as_array().unwrap().iter().find(|inp| {
                let n = inp["name"].as_str().unwrap_or("");
                (n.to_ascii_lowercase().contains("position") || inp["semantic"].as_u64() == Some(0))
                    && inp["components"].as_u64().unwrap_or(0) >= 3
            }).expect("flame position input");
            let w: [f32; 3] = std::array::from_fn(|c| f32::from_bits(pos["words"][c].as_u64().unwrap() as u32));
            flame_positions.push((li, w));
            assert!(
                w[0] >= fa_min[0] - 0.25 && w[0] <= fa_max[0] + 0.25
                    && w[2] >= fa_min[2] - 0.25 && w[2] <= fa_max[2] + 0.25
                    && w[1] >= 1.5 && w[1] <= fa_max[1],
                "forest_altar flame layer {li} at {w:?} outside rock bounds min={fa_min:?} max={fa_max:?}"
            );
        }
        assert!(fa_s0.alive(1) > 0, "forest_altar Neutral warm candle light (layer 1) must be live");
        let mut fa_s1 = crate::map_particles::cast::new_instance(
            fa_prog.clone(),
            InstanceConfig { object_state: Some(1), owner_q: Some([0., 0., 0., 1.]), ..Default::default() },
        ).unwrap();
        for _ in 0..30 {
            fa_s1.tick_frame(1.0 / 60.0).unwrap();
        }
        assert!(fa_s1.alive(3) > 0, "forest_altar Operating red light (layer 3) must be live");
        let mut fa_s2 = crate::map_particles::cast::new_instance(
            fa_prog.clone(),
            InstanceConfig { object_state: Some(2), owner_q: Some([0., 0., 0., 1.]), ..Default::default() },
        ).unwrap();
        for _ in 0..60 {
            fa_s2.tick_frame(1.0 / 60.0).unwrap();
        }
        for li in [7usize, 9, 11, 13, 16, 18, 20, 22, 24, 26] {
            assert!(fa_s2.alive(li) > 0, "forest_altar Opened smoke layer {li} must be live");
        }
        eprintln!(
            "forest_altar verified: rock bounds min={fa_min:?} max={fa_max:?}; 10 Neutral candle flames={flame_positions:?}"
        );

        // 2. holy_shrine_act_1 (objects.txt 260): installed asset routes only __e_Operating and omits special1.model.
        let hs_path = "data/hd/objects/shrines_other/holy_shrine_act_1.json";
        let hs_json: Value = serde_json::from_slice(&gf.read(hs_path).unwrap()).unwrap();
        let (hs_q, hs_vfx) = resolve_definition_vfx(root, &hs_json);
        assert_eq!(hs_q, [0., 0., 0., 1.]);
        assert_eq!(hs_vfx.len(), 1);
        assert!(!gf.contains("data/hd/objects/shrines_other/holy_shrine_act_1/model/special1.model"));
        assert!(!gf.contains("data/hd/objects/shrines_other/holy_shrine_act_1/model/special1_lod0.model"));
        let hs_prog = EffectProgram::bind(&gf.read(&hs_vfx[0].filename).unwrap()).map_err(|e| e.0).unwrap();
        assert!(!hs_prog.routes.iter().any(|r| r.channel == "__e_Neutral"), "holy_shrine_act_1 has no __e_Neutral routes");
        assert!(hs_prog.routes.iter().any(|r| r.channel == "__e_Operating"), "holy_shrine_act_1 routes __e_Operating");

        // 3. snake_woman_shrine (objects.txt 116): EntityAttachmentDefinitionComponent targetbone lifts brazier flames.
        let sw_path = "data/hd/objects/shrines_other/snake_woman_shrine.json";
        let sw_bytes = gf.read(sw_path).expect("snake_woman_shrine.json");
        let sw_def = crate::object_pick::ObjectDefinition::parse(sw_path, &sw_bytes).unwrap();
        let sw_root = crate::object_pick::root_world(&sw_def, [0., 0.], 0.).unwrap();
        let sw_parts = crate::object_pick::part_worlds(&sw_def, &sw_root).unwrap();
        let sw_model_bytes = gf.read("data/hd/objects/shrines_other/snake_woman_shrine/model/torso_lod0.model").unwrap();
        let sw_model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(&sw_model_bytes).unwrap()).unwrap();
        let (mut sw_min, mut sw_max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for mesh in &sw_model.meshes {
            for v in &mesh.vertices {
                let p = xf(&sw_parts[0], v.position);
                for c in 0..3 {
                    sw_min[c] = sw_min[c].min(p[c]);
                    sw_max[c] = sw_max[c].max(p[c]);
                }
            }
        }
        let sw_json: Value = serde_json::from_slice(&sw_bytes).unwrap();
        let sw_skel = gf.read("data/hd/objects/shrines_other/snake_woman_shrine/skeleton/snake_woman_shrine.skeleton").unwrap();
        let l_bone = crate::map_cows::bind_bone_world(&sw_skel, "L_brazier_smoke_jnt").unwrap();
        let r_bone = crate::map_cows::bind_bone_world(&sw_skel, "R_brazier_smoke_jnt").unwrap();
        let (_, sw_raw) = definition_vfx(&sw_json);
        let (sw_q, sw_resolved) = resolve_definition_vfx(root, &sw_json);
        assert_eq!(sw_q, [0., 0., 0., 1.]);
        assert_eq!(sw_resolved.len(), 2);
        eprintln!(
            "snake_woman_shrine bounds min={sw_min:?} max={sw_max:?}; L_bone_t={:?} R_bone_t={:?}; raw={:?} -> resolved={:?}",
            &l_bone[12..15],
            &r_bone[12..15],
            sw_raw.iter().map(|v| (&v.entity, v.local)).collect::<Vec<_>>(),
            sw_resolved.iter().map(|v| (&v.entity, v.local)).collect::<Vec<_>>(),
        );
        // Verify raw fallback was near floor (|y| < 1.0) while bone-resolved sits at elevated brazier height.
        for v in &sw_raw {
            assert!(v.local[1].abs() < 1.0, "expected unattached raw offset near floor, got {:?}", v.local);
        }
        for v in &sw_resolved {
            assert!(
                v.local[1] > 2.0 && v.local[1] <= f64::from(sw_max[1]) + 1.5,
                "snake_woman_shrine {} resolved Y={:.2} must sit at brazier height (model max Y={:.2})",
                v.entity, v.local[1], sw_max[1]
            );
            assert!(
                v.local[0] >= f64::from(sw_min[0]) - 1.5 && v.local[0] <= f64::from(sw_max[0]) + 1.5
                    && v.local[2] >= f64::from(sw_min[2]) - 1.5 && v.local[2] <= f64::from(sw_max[2]) + 1.5,
                "snake_woman_shrine {} resolved XZ={:?} outside statue bounds min={sw_min:?} max={sw_max:?}",
                v.entity, v.local
            );
        }
        // Audit all installed object definitions for EntityAttachmentDefinitionComponent + VfxDefinitionComponent.
        let mut bone_attached_objects = Vec::new();
        for name in gf.paths().filter(|p| p.starts_with("data/hd/objects/") && p.ends_with(".json") && !p.contains("state_machine")) {
            let Ok(bytes) = gf.read(name) else { continue };
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            let has_vfx_attach = v["entities"].as_array().into_iter().flatten().any(|e| {
                let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
                comps.iter().any(|c| c["type"] == "VfxDefinitionComponent")
                    && comps.iter().any(|c| c["type"] == "EntityAttachmentDefinitionComponent")
            });
            if has_vfx_attach {
                let (_, raw) = definition_vfx(&v);
                let (_, res) = resolve_definition_vfx(root, &v);
                bone_attached_objects.push((name.to_string(), raw.len(), res.iter().map(|x| (x.entity.clone(), x.local)).collect::<Vec<_>>()));
            }
        }
        eprintln!("installed object definitions with bone-attached VFX ({}): {bone_attached_objects:?}", bone_attached_objects.len());
        assert!(
            bone_attached_objects.iter().any(|(n, _, _)| n.ends_with("snake_woman_shrine.json")),
            "snake_woman_shrine.json must be discovered in installed object scan"
        );

        // 4. All 10 floating shrine icons (codes 6..=15) and player shrine states (128..=137).
        let overlay_txt = String::from_utf8_lossy(&gf.read("data/global/excel/overlay.txt").unwrap()).into_owned();
        let terms = overlay_object_terms(&overlay_txt).unwrap();
        for &(code, name) in &SHRINE_ICONS {
            assert_eq!(terms.get(name), Some(&14), "overlay.txt {name} Height1 must be 14");
            let def_path = shrine_icon(code).unwrap_or_else(|| panic!("missing icon for shrine code {code}"));
            let ov_json: Value = serde_json::from_slice(&gf.read(def_path).unwrap()).unwrap();
            let (_, ov_vfx) = definition_vfx(&ov_json);
            assert_eq!(ov_vfx.len(), 1, "{def_path} must have 1 VFX entity");
            let prog = Arc::new(EffectProgram::bind(&gf.read(&ov_vfx[0].filename).unwrap()).map_err(|e| e.0).unwrap());
            let mut inst = crate::map_particles::cast::new_instance(
                prog.clone(),
                InstanceConfig { owner_q: Some([0., 0., 0., 1.]), ..Default::default() },
            ).unwrap();
            for _ in 0..60 {
                inst.tick_frame(1.0 / 60.0).unwrap();
            }
            let alive_total: usize = (0..prog.layers.len()).map(|l| inst.alive(l)).sum();
            assert!(alive_total > 0, "shrine icon {name} must have live particles at 1 s");
        }
        let states_txt = String::from_utf8_lossy(&gf.read("data/global/excel/states.txt").unwrap()).into_owned();
        let mut lines = states_txt.lines();
        let hdr: Vec<&str> = lines.next().unwrap().split('\t').map(str::trim).collect();
        let i_state = hdr.iter().position(|h| *h == "state").unwrap();
        let i_id = hdr.iter().position(|h| *h == "*ID").unwrap();
        let i_ov1 = hdr.iter().position(|h| *h == "overlay1").unwrap();
        let mut verified_states = 0usize;
        for line in lines {
            let cells: Vec<&str> = line.split('\t').collect();
            let Some(id) = cells.get(i_id).and_then(|c| c.trim().parse::<u16>().ok()) else { continue };
            if (128..=137).contains(&id) {
                let ov1 = cells.get(i_ov1).map(|c| c.trim()).unwrap_or("");
                let hold = crate::world_frame::unit_overlay::HOLDS
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(ov1))
                    .unwrap_or_else(|| panic!("states.txt row {id} ({}) overlay1 {ov1:?} missing from HOLDS", cells[i_state]));
                assert!(gf.contains(hold.definition), "missing installed overlay {}", hold.definition);
                verified_states += 1;
            }
        }
        assert_eq!(verified_states, 10, "all 10 shrine buff states 128..=137 must map to HOLDS");
    }
}
