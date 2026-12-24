//! Client-only boss death-event VFX controls in connected gameplay.
//!
//! Strictly driven by installed D2R `missiles.txt` / `missiles.json` / `.particles` rows:
//! - Blood Raven (`brdeathcontrol` 284, `pCltDoFunc 21`, Range 375):
//!   `brdeathsmokenu`, `brdeathspiritnu`, radial `brdeathlightningbolt` (`Lightning_BR.particles`) +
//!   `brdeathlightninghit` (`LightningStrike.particles`), with `bloodraven_mist_begin` /
//!   `bloodraven_mist_loop` / `bloodraven_mist_end` and `amazon_lightning_1` audio cues.
//! - Duriel (`durieldeathcontrol` 363, `pCltDoFunc 36`, Range 400):
//!   falling `durieldeathrock` (`Duriel_rock_large.particles`) shattering into `durieldeathdebris`
//!   (`Duriel_rock_small.particles`), with `andariel_rock_1` audio cues (paired with `DURIEL_DEATH` shake).
//! - Mephisto (`mephistodeathcontrol` 299, `pCltDoFunc 26`, Range 275 + `mephistohole*` 358..362):
//!   opening chasm `mephistoholebirth` -> `mephistoholeneutral` -> `mephistoholedeath` -> `mephistoholedead`,
//!   radiating `mephistofirewallmaker` -> `mephistofirewall`, and erupting `mephistoflyingrocksbig` ->
//!   `mephistoexplosionbig` + `mephistoflyingrockssmall` -> `mephistoexplosionsmall`, with
//!   `sorceress_fireball_impact_1`, `sorceress_firebolt_impact_1`, and bounded `object_fire_loop_magic`.
//! - Baal (`baalfx control` 625, `pCltDoFunc 64`, Range 650):
//!   `baalfx baal head appear`, rising `baalfx baal head 1..3`, fleeing `baalfx spirit 1`, and
//!   falling `baalfx tyreal debris 1..3` -> `baalfx tyreal debris break`, with `baal_deathhead_2..3`,
//!   `quest_hellforge_soul_1`, and `andariel_rock_1` audio cues (paired with `WORLDSTONE` shake).
//! - Shenk the Overseer (`overseercontrol` 602, `pCltDoFunc 61`, Range 500; SuperUnique `Siege Boss`):
//!   Act V catapult bombardment around Shenk's death point with skyfall trajectories (`skills.txt`
//!   `cltcalc1 = 16` fall rate, `missiles.txt` `Range = 25` flight frames) and ground impact bursts:
//!   `catapult meteor ball` -> `meteorexplode` + `fireexplode` + `moltenboulder-flyingrocks` +
//!   `catapult meteor fire`, `catapult spike ball` -> `fireexplode` + `catapult spike explosion` +
//!   `catapult spike in air` -> `catapult spike on ground`, `catapult cold ball` ->
//!   `catapult cold explosion`, `catapult plague ball` -> `poisonpuff` + `catapult plague cloud`,
//!   and `catapultchargedball` -> `catapultchargedballbolt`, with `catapult_attack`,
//!   `sorceress_meteor_impact`, `sorceress_fireball_impact_1`, `sorceress_firebolt_impact_1`,
//!   `sorceress_iceblast_impact_1`, `sandmaggotmama_goo_hit_1`, and `amazon_lightning_1`.
//!
//! Off switch: `D2R_BOSS_DEATH_FX=0`.

use super::andariel::{fixed_unit, row_plan, seed_of, server_pose, Cue, Seed};
use super::meteor::MeteorFall;
use super::{EffectUnit, Straight};
use crate::map_particles::cast::{json_of, tsv_rows, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::diablo::CLASSIC_HZ;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_BOSS_DEATH_FX";
pub const PACK_KEY_BASE: u32 = 0x1208_C000;

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// Prepared-cache parameter tag so boss death missile bundles repack cleanly.
pub fn params() -> &'static str {
    if on() { " boss-death-fx-skyfall" } else { "" }
}

/// Catapult skyfall flight duration (`missiles.txt` `Range = 25` frames = 1.0 s at 25 Hz)
/// and fall rate (`skills.txt` `cltcalc1 = 16` "Missile Fall Rate").
pub const CATAPULT_FALL_FRAMES: u32 = 25;
pub const CATAPULT_FALL_RATE: i64 = 16;
/// Default diagonal slide rate (legacy-3D units per 25 Hz frame) matching Meteor/Armageddon skyfall angle.
pub const CATAPULT_SLIDE_RATE: i64 = 14;

/// Falling catapult projectile programs whose ribbon/trail layers need a moving skyfall capacity host
/// during packing (`missiles.txt` sets `Vel = 0` on catapult balls because motion comes from legacy-3D Z fall).
pub const CATAPULT_FALL_PROGRAMS: [&str; 5] = [
    "data/hd/vfx/particles/missiles/meteor/vfx_meteor_catapult_ball.particles",
    "data/hd/vfx/particles/missiles/bighead_lightning_missile/bighead_lightning_missile.particles",
    "data/hd/vfx/particles/missiles/expansion_catapultpoisonbomb/vfx_catapult_poisonBomb.particles",
    "data/hd/vfx/particles/missiles/ice_IceFrozenOrb/fx_ice_frozen_orb.particles",
    "data/hd/vfx/particles/missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles",
];

pub fn is_catapult_fall_program(source: &str) -> bool {
    let norm = source.replace('\\', "/");
    CATAPULT_FALL_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(norm.trim()))
}

/// Pack options for falling catapult projectiles: reserves ribbon/trail particle capacity on the
/// skyfall trajectory so distance-driven fire and lightning ribbons render across the full descent.
pub fn catapult_pack_options(
    plan: &MissilePlan,
    spec: &crate::prepared::packaging::EffectSpec,
    mut opt: crate::prepared::packaging::PackOptions,
) -> crate::prepared::packaging::PackOptions {
    if !on() || !is_catapult_fall_program(&plan.program) {
        return opt;
    }
    let sf = Skyfall {
        frames: CATAPULT_FALL_FRAMES,
        fall_rate: CATAPULT_FALL_RATE,
        slide_x: CATAPULT_SLIDE_RATE,
        slide_z: 0,
    };
    let f = sf.into_motion();
    let flight = crate::prepared::packaging::EffectFlight {
        sim: spec.sim.clone(),
        velocity: f.step.map(|v| v * CLASSIC_HZ),
        q: [0.0, 0.0, 0.0, 1.0],
        range_s: Some(f.frames as f32 / CLASSIC_HZ),
    };
    opt.capacity_hosts.push(crate::prepared::packaging::SimulationHost(Arc::new(flight)));
    opt.capacity_ribbons = true;
    opt.uber_fresnel_bools = true;
    opt
}

/// Duriel falling rock and shattering debris programs (`Diablo_Standard_Mesh.pkma` with GR2 rock albedo).
pub const DURIEL_ROCK_PROGRAMS: [&str; 2] = [
    "data/hd/vfx/particles/missiles/rock_large/duriel_rock_large.particles",
    "data/hd/vfx/particles/missiles/rock_small/duriel_rock_small.particles",
];

/// True when `source` is a Duriel death falling-rock/debris program needing GR2 `StandardMaterial` albedo.
pub fn is_duriel_rock_program(source: &str) -> bool {
    let norm = source.replace('\\', "/");
    DURIEL_ROCK_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(norm.trim()))
}

/// Installed `missiles.txt` rows packed for client-only boss death controls.
pub const ROWS: &[&str] = &[
    // Blood Raven (brdeathcontrol 284)
    "brdeathlightningbolt",
    "brdeathlightninghit",
    "brdeathsmokenu",
    "brdeathspiritnu",
    // Duriel (durieldeathcontrol 363)
    "durieldeathrock",
    "durieldeathdebris",
    // Mephisto (mephistodeathcontrol 299 + mephistohole* 358..362)
    "mephistofirewallmaker",
    "mephistofirewall",
    "mephistoflyingrocksbig",
    "mephistoexplosionbig",
    "mephistoflyingrockssmall",
    "mephistoexplosionsmall",
    "mephistoholebirth",
    "mephistoholeneutral",
    "mephistoholedeath",
    "mephistoholedead",
    // Baal (baalfx control 625)
    "baalfx baal head appear",
    "baalfx baal head 1",
    "baalfx baal head 2",
    "baalfx baal head 3",
    "baalfx spirit 1",
    "baalfx tyreal debris 1",
    "baalfx tyreal debris 2",
    "baalfx tyreal debris 3",
    "baalfx tyreal debris break",
    // Shenk the Overseer (overseercontrol 602)
    "catapult meteor ball",
    "catapult meteor fire",
    "moltenboulder-flyingrocks",
    "meteorexplode",
    "fireexplode",
    "catapult spike ball",
    "catapult spike explosion",
    "catapult spike in air",
    "catapult spike on ground",
    "catapult cold ball",
    "catapult cold explosion",
    "catapult plague ball",
    "catapult plague cloud",
    "poisonpuff",
    "catapultchargedball",
    "catapultchargedballbolt",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BossDeathKind {
    BloodRaven,
    Duriel,
    Mephisto,
    Baal,
    Shenk,
}

#[derive(Clone, Copy, Debug)]
pub struct BossDeath {
    pub kind: BossDeathKind,
    pub monster: u32,
    pub seed: u32,
}

/// Legacy-3D angled skyfall trajectory reaching the target ground offset after `frames` 25 Hz frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Skyfall {
    pub frames: u32,
    pub fall_rate: i64,
    pub slide_x: i64,
    pub slide_z: i64,
}

impl Skyfall {
    pub fn into_motion(self) -> MeteorFall {
        let frames = self.frames.max(1) as i64;
        let pos = [
            -self.slide_x * frames * 2048,
            -self.slide_z * frames * 2048,
            self.fall_rate * frames * 2048,
        ];
        let vel = [self.slide_x * 2048, self.slide_z * 2048, -self.fall_rate * 2048];
        MeteorFall::from_payload(pos, vel, self.frames.max(1))
    }
}

/// Authentic Worldstone ceiling debris fall duration (25 classic 25 Hz frames = 1.00 s).
pub const BAAL_DEBRIS_FALL_FRAMES: u32 = 25;
/// Authentic Worldstone ceiling debris start altitude: 250 classic vertical units projected to HD world units
/// (`250 * sqrt(6) / 24`, matching `meteor::legacy3d_world`).
pub const BAAL_DEBRIS_START_HEIGHT_HD: f32 = 25.515_518;

/// Straight vertical fall from `anchor` down by `drop_height` HD units over `fall_s` seconds,
/// keeping an upright orientation so `xform_w2w` Standard-body ceiling chunks visibly drop to the floor.
#[derive(Clone, Copy, Debug)]
pub struct VerticalFall {
    pub drop_height: f32,
    pub fall_s: f32,
}

impl VerticalFall {
    pub fn y_offset(&self, t: f32) -> f32 {
        if self.fall_s <= 0.0 {
            return -self.drop_height;
        }
        let frac = (t.max(0.0) / self.fall_s).min(1.0);
        -self.drop_height * frac
    }
}

impl super::EffectMotion for VerticalFall {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        ([0.0, self.y_offset(t), 0.0], [0.0, -1.0, 0.0])
    }
    fn speed_at(&self, t: f32) -> f32 {
        if self.fall_s > 0.0 && t >= 0.0 && t < self.fall_s {
            self.drop_height / self.fall_s
        } else {
            0.0
        }
    }
    fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
        Some([0.0, 0.0, 0.0, 1.0])
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnItem {
    pub frame: u32,
    pub row: &'static str,
    /// Offset from the boss death point in subtiles.
    pub offset: [f32; 2],
    /// Optional straight-line heading (unit XZ) when moving outward/along a path.
    pub dir: Option<[f32; 2]>,
    /// Optional override of life duration in frames (None = missile row Range).
    pub life_frames: Option<u32>,
    /// Optional ceiling drop height in HD world units above the landing floor.
    pub fall_height: Option<f32>,
}

impl SpawnItem {
    fn ground(frame: u32, row: &'static str, offset: [f32; 2], dir: Option<[f32; 2]>, life_frames: Option<u32>) -> Self {
        Self { frame, row, offset, dir, life_frames, fall_height: None }
    }
    fn falling(frame: u32, row: &'static str, offset: [f32; 2], life_frames: u32, fall_height: f32) -> Self {
        Self { frame, row, offset, dir: None, life_frames: Some(life_frames), fall_height: Some(fall_height) }
    }
}

/// A falling projectile spawned high in the sky along a legacy-3D `Skyfall` trajectory and
/// hidden immediately on ground impact (transforming cleanly into its ground impact explosion).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyfallSpawn {
    pub frame: u32,
    pub row: &'static str,
    /// Ground impact offset from the boss death point in subtiles.
    pub offset: [f32; 2],
    pub skyfall: Skyfall,
}

/// Optional bounded looping sound played alongside a boss death control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopCue {
    pub sound: &'static str,
    pub start_frame: u32,
    pub end_frame: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeathSchedule {
    pub spawns: Vec<SpawnItem>,
    pub skyfalls: Vec<SkyfallSpawn>,
    pub cues: Vec<Cue>,
    pub loop_cue: Option<LoopCue>,
}

fn rand_disc(seed: &mut Seed, radius: i32) -> [f32; 2] {
    let span = (2 * radius + 1).max(1) as u32;
    for _ in 0..6 {
        let dx = seed.rand(span) as i32 - radius;
        let dy = seed.rand(span) as i32 - radius;
        if dx * dx + dy * dy <= radius * radius {
            return [dx as f32, dy as f32];
        }
    }
    [0.0, 0.0]
}

fn rand_dir(seed: &mut Seed) -> [f32; 2] {
    let idx = seed.rand(32) as f32;
    let a = idx * std::f32::consts::TAU / 32.0;
    [a.cos(), a.sin()]
}

/// Pure deterministic schedule of visual spawns and sound cues for a boss death control.
pub fn schedule(kind: BossDeathKind, seed_word: u32) -> DeathSchedule {
    let mut seed = Seed::new(seed_word);
    let mut spawns = Vec::new();
    let mut skyfalls = Vec::new();
    let mut cues = Vec::new();
    let mut loop_cue = None;

    match kind {
        BossDeathKind::BloodRaven => {
            // `brdeathsmokes1` (60f) -> `brdeathsmokenu` (340f); `brdeathspirits1` (60f) -> `brdeathspiritnu` (340f).
            cues.push(Cue { frame: 0, sound: "bloodraven_mist_begin", offset: [0.0; 2] });
            loop_cue = Some(LoopCue { sound: "bloodraven_mist_loop", start_frame: 60, end_frame: 380 });
            cues.push(Cue { frame: 380, sound: "bloodraven_mist_end", offset: [0.0; 2] });
            spawns.push(SpawnItem::ground(40, "brdeathsmokenu", [0.0; 2], None, Some(340)));
            spawns.push(SpawnItem::ground(40, "brdeathspiritnu", [0.0; 2], None, Some(340)));

            // `brdeathcontrol` (Range 375, CltParam1 20): periodic radial lightning bolts (`brdeathlightningbolt`,
            // TravelSound `amazon_lightning_1`) with `brdeathlightninghit` impact flash.
            let mut f = 15u32;
            while f <= 355 {
                let bursts = if (100..=260).contains(&f) { 2 } else { 1 };
                for _ in 0..bursts {
                    let dir = rand_dir(&mut seed);
                    spawns.push(SpawnItem::ground(f, "brdeathlightningbolt", [0.0; 2], Some(dir), None));
                    let hit_r = 4.0 + (seed.rand(8) as f32);
                    let hit_off = [dir[0] * hit_r, dir[1] * hit_r];
                    spawns.push(SpawnItem::ground(f + 6, "brdeathlightninghit", hit_off, None, None));
                    cues.push(Cue { frame: f, sound: "amazon_lightning_1", offset: [0.0; 2] });
                }
                f += 20;
            }
        }
        BossDeathKind::Duriel => {
            // `durieldeathcontrol` (Range 400): falling rocks across the lair (`durieldeathrock`, Range 40)
            // shattering into `durieldeathdebris` shards (`andariel_rock_1` HitSound).
            let mut f = 20u32;
            while f <= 340 {
                let count = if (75..=225).contains(&f) { 2 } else { 1 };
                for _ in 0..count {
                    let off = rand_disc(&mut seed, 14);
                    spawns.push(SpawnItem::ground(f, "durieldeathrock", off, None, Some(18)));
                    let hit_f = f + 14;
                    cues.push(Cue { frame: hit_f, sound: "andariel_rock_1", offset: off });
                    for _ in 0..3 {
                        let d = rand_dir(&mut seed);
                        spawns.push(SpawnItem::ground(hit_f, "durieldeathdebris", off, Some(d), Some(25)));
                    }
                }
                f += 14;
            }
        }
        BossDeathKind::Mephisto => {
            // Chasm lifecycle beneath Mephisto: delay 50 -> birth 25 -> neutral 225 -> death 25 -> dead 400.
            spawns.push(SpawnItem::ground(50, "mephistoholebirth", [0.0; 2], None, Some(25)));
            spawns.push(SpawnItem::ground(75, "mephistoholeneutral", [0.0; 2], None, Some(225)));
            spawns.push(SpawnItem::ground(300, "mephistoholedeath", [0.0; 2], None, Some(25)));
            spawns.push(SpawnItem::ground(325, "mephistoholedead", [0.0; 2], None, Some(250)));

            loop_cue = Some(LoopCue { sound: "object_fire_loop_magic", start_frame: 16, end_frame: 275 });

            // `mephistodeathcontrol` (Range 275, CltParam1 16, CltParam2 4, CltParam3 20):
            // radiating `mephistofirewallmaker` trails dropping `mephistofirewall` flames.
            let mut f = 16u32;
            while f <= 240 {
                let dir = rand_dir(&mut seed);
                spawns.push(SpawnItem::ground(f, "mephistofirewallmaker", [0.0; 2], Some(dir), Some(40)));
                for step in 1..=7 {
                    let dist = (step as f32) * 1.4;
                    spawns.push(SpawnItem::ground(
                        f + step * 5,
                        "mephistofirewall",
                        [dir[0] * dist, dir[1] * dist],
                        None,
                        Some(30),
                    ));
                }
                f += 24;
            }

            // Erupting `mephistoflyingrocksbig` -> `mephistoexplosionbig` + secondary `mephistoflyingrockssmall` -> `mephistoexplosionsmall`.
            let mut rf = 12u32;
            while rf <= 252 {
                let dir = rand_dir(&mut seed);
                let dist = 3.0 + (seed.rand(10) as f32);
                let land = [dir[0] * dist, dir[1] * dist];
                spawns.push(SpawnItem::ground(rf, "mephistoflyingrocksbig", [0.0; 2], Some(dir), Some(14)));
                let hit_f = rf + 14;
                spawns.push(SpawnItem::ground(hit_f, "mephistoexplosionbig", land, None, None));
                cues.push(Cue { frame: hit_f, sound: "sorceress_fireball_impact_1", offset: land });

                let sdir = rand_dir(&mut seed);
                let sland = [land[0] + sdir[0] * 3.0, land[1] + sdir[1] * 3.0];
                spawns.push(SpawnItem::ground(hit_f, "mephistoflyingrockssmall", land, Some(sdir), Some(10)));
                spawns.push(SpawnItem::ground(hit_f + 10, "mephistoexplosionsmall", sland, None, None));
                cues.push(Cue { frame: hit_f + 10, sound: "sorceress_firebolt_impact_1", offset: sland });
                rf += 20;
            }
        }
        BossDeathKind::Baal => {
            // `baalfx control` (Range 650): swirling vortex + three Baal spectral death heads + escaping spirits
            // + falling Worldstone ceiling debris from high above onto walkable chamber floor.
            spawns.push(SpawnItem::ground(10, "baalfx baal head appear", [0.0; 2], None, Some(360)));
            spawns.push(SpawnItem::ground(25, "baalfx baal head 1", [-1.5, -1.0], None, Some(260)));
            spawns.push(SpawnItem::ground(65, "baalfx baal head 2", [1.8, -0.8], None, Some(260)));
            cues.push(Cue { frame: 65, sound: "baal_deathhead_2", offset: [1.8, -0.8] });
            spawns.push(SpawnItem::ground(105, "baalfx baal head 3", [0.0, 1.8], None, Some(260)));
            cues.push(Cue { frame: 105, sound: "baal_deathhead_3", offset: [0.0, 1.8] });

            // Fleeing spirits (`baalfx spirit 1`, Vel 10, TravelSound `quest_hellforge_soul_1`).
            let mut sf = 35u32;
            while sf <= 355 {
                let dir = rand_dir(&mut seed);
                spawns.push(SpawnItem::ground(sf, "baalfx spirit 1", [0.0; 2], Some(dir), Some(90)));
                if sf % 70 == 35 {
                    cues.push(Cue { frame: sf, sound: "quest_hellforge_soul_1", offset: [0.0; 2] });
                }
                sf += 35;
            }

            // Falling Worldstone ceiling stones (`baalfx tyreal debris 1..3` -> `baalfx tyreal debris break`).
            // Each chunk starts at `BAAL_DEBRIS_START_HEIGHT_HD` above the floor and falls straight down over
            // `BAAL_DEBRIS_FALL_FRAMES` (1.00 s), then breaks on impact.
            const DEBRIS: [&str; 3] = [
                "baalfx tyreal debris 1",
                "baalfx tyreal debris 2",
                "baalfx tyreal debris 3",
            ];
            let mut df = 45u32;
            while df <= 620 {
                let drops = if df <= 320 { 2usize } else { 1usize };
                for idx in 0..drops {
                    let drop_f = df + (idx as u32) * 8;
                    if drop_f > 620 {
                        break;
                    }
                    let off = rand_disc(&mut seed, 10);
                    let row = DEBRIS[seed.rand(3) as usize];
                    spawns.push(SpawnItem::falling(
                        drop_f,
                        row,
                        off,
                        BAAL_DEBRIS_FALL_FRAMES,
                        BAAL_DEBRIS_START_HEIGHT_HD,
                    ));
                    let hit = drop_f + BAAL_DEBRIS_FALL_FRAMES;
                    spawns.push(SpawnItem::ground(hit, "baalfx tyreal debris break", off, None, Some(60)));
                    cues.push(Cue { frame: hit, sound: "baal_defeated_rocks_hd1", offset: off });
                }
                df += 16;
            }
        }
        BossDeathKind::Shenk => {
            // `overseercontrol` (Range 500, `pCltDoFunc 61`): Act V Bloody Foothills catapult
            // bombardment around Shenk's death point. Each projectile arcs down from high above
            // the viewport (`skills.txt` `cltcalc1 = 16`, `missiles.txt` `Range = 25`), hides
            // cleanly on impact, and erupts into its `missiles.txt` ground explosion + debris.
            let mut f = 10u32;
            let mut volley = 0u32;
            while f <= 416 {
                let count = if (110..=260).contains(&f) {
                    3
                } else if (40..=340).contains(&f) {
                    2
                } else {
                    1
                };
                if volley % 3 == 0 {
                    cues.push(Cue { frame: f, sound: "catapult_attack", offset: [0.0; 2] });
                }
                for _ in 0..count {
                    let off = rand_disc(&mut seed, 15);
                    let slide_x = 12 + seed.rand(7) as i64;
                    let slide_z = (seed.rand(9) as i64) - 4;
                    let sf = Skyfall {
                        frames: CATAPULT_FALL_FRAMES,
                        fall_rate: CATAPULT_FALL_RATE,
                        slide_x,
                        slide_z,
                    };
                    let hit = f + sf.frames;
                    match seed.rand(8) {
                        0..=2 => {
                            // `catapult meteor ball` (422) -> `meteorexplode` + `fireexplode` +
                            // `moltenboulder-flyingrocks` + `catapult meteor fire` patch.
                            skyfalls.push(SkyfallSpawn { frame: f, row: "catapult meteor ball", offset: off, skyfall: sf });
                            spawns.push(SpawnItem::ground(hit, "meteorexplode", off, None, Some(16)));
                            spawns.push(SpawnItem::ground(hit, "fireexplode", off, None, Some(14)));
                            for r in 0..4 {
                                let a = (r as f32) * std::f32::consts::FRAC_PI_2 + (seed.rand(8) as f32) * 0.2;
                                spawns.push(SpawnItem::ground(
                                    hit,
                                    "moltenboulder-flyingrocks",
                                    off,
                                    Some([a.cos(), a.sin()]),
                                    Some(16),
                                ));
                            }
                            for fo in [[0.0, 0.0], [1.8, -1.2], [-1.6, 1.4]] {
                                spawns.push(SpawnItem::ground(
                                    hit + 2,
                                    "catapult meteor fire",
                                    [off[0] + fo[0], off[1] + fo[1]],
                                    None,
                                    Some(90),
                                ));
                            }
                            cues.push(Cue {
                                frame: hit,
                                sound: if seed.rand(2) == 0 { "sorceress_meteor_impact" } else { "sorceress_fireball_impact_1" },
                                offset: off,
                            });
                        }
                        3..=4 => {
                            // `catapult spike ball` (411) -> `fireexplode` (`CltHitSubMissile2`) +
                            // `catapult spike explosion` + flying/grounded fire spikes.
                            skyfalls.push(SkyfallSpawn { frame: f, row: "catapult spike ball", offset: off, skyfall: sf });
                            spawns.push(SpawnItem::ground(hit, "fireexplode", off, None, Some(14)));
                            spawns.push(SpawnItem::ground(hit, "catapult spike explosion", off, None, Some(36)));
                            for k in 0..4 {
                                let a = (k as f32) * std::f32::consts::FRAC_PI_2 + 0.35;
                                let d = [a.cos(), a.sin()];
                                spawns.push(SpawnItem::ground(
                                    hit,
                                    "catapult spike in air",
                                    off,
                                    Some(d),
                                    Some(12),
                                ));
                                let land = [off[0] + d[0] * 3.5, off[1] + d[1] * 3.5];
                                spawns.push(SpawnItem::ground(
                                    hit + 12,
                                    "catapult spike on ground",
                                    land,
                                    None,
                                    Some(75),
                                ));
                            }
                            cues.push(Cue { frame: hit, sound: "sorceress_fireball_impact_1", offset: off });
                            cues.push(Cue { frame: hit + 6, sound: "sorceress_firebolt_impact_1", offset: off });
                        }
                        5 => {
                            // `catapult cold ball` (416) -> shattering `catapult cold explosion` burst.
                            skyfalls.push(SkyfallSpawn { frame: f, row: "catapult cold ball", offset: off, skyfall: sf });
                            spawns.push(SpawnItem::ground(hit, "catapult cold explosion", off, None, Some(18)));
                            for k in 0..3 {
                                let a = (k as f32) * (std::f32::consts::TAU / 3.0) + 0.5;
                                spawns.push(SpawnItem::ground(
                                    hit,
                                    "catapult cold explosion",
                                    off,
                                    Some([a.cos(), a.sin()]),
                                    Some(15),
                                ));
                            }
                            cues.push(Cue { frame: hit, sound: "sorceress_iceblast_impact_1", offset: off });
                        }
                        6 => {
                            // `catapult plague ball` (419) -> billowing `poisonpuff` + `catapult plague cloud`.
                            // `sandmaggotmama_goo_1` maps to `none.flac` in installed `sounds.txt`;
                            // `sandmaggotmama_goo_hit_1` resolves to the installed HD goo-hit audio.
                            skyfalls.push(SkyfallSpawn { frame: f, row: "catapult plague ball", offset: off, skyfall: sf });
                            for po in [[0.0, 0.0], [1.8, 0.8], [-1.6, -1.0]] {
                                let p = [off[0] + po[0], off[1] + po[1]];
                                spawns.push(SpawnItem::ground(hit, "poisonpuff", p, None, Some(35)));
                                spawns.push(SpawnItem::ground(hit, "catapult plague cloud", p, None, Some(60)));
                            }
                            cues.push(Cue { frame: hit, sound: "sandmaggotmama_goo_hit_1", offset: off });
                        }
                        _ => {
                            // `catapultchargedball` (407) -> 6 radial `catapultchargedballbolt` (`cHitPar1 4 + cHitPar2 2`).
                            skyfalls.push(SkyfallSpawn { frame: f, row: "catapultchargedball", offset: off, skyfall: sf });
                            for b in 0..6 {
                                let a = (b as f32) * (std::f32::consts::TAU / 6.0) + 0.4;
                                spawns.push(SpawnItem::ground(
                                    hit,
                                    "catapultchargedballbolt",
                                    off,
                                    Some([a.cos(), a.sin()]),
                                    Some(20),
                                ));
                            }
                            cues.push(Cue { frame: hit, sound: "amazon_lightning_1", offset: off });
                        }
                    }
                }
                f += 14;
                volley += 1;
            }
        }
    }

    spawns.sort_by_key(|s| s.frame);
    skyfalls.sort_by_key(|s| s.frame);
    cues.sort_by_key(|c| c.frame);
    DeathSchedule { spawns, skyfalls, cues, loop_cue }
}

pub fn seed_for(monster: u32) -> u32 {
    seed_of(monster)
}

fn build_plans(read: Read) -> Result<BTreeMap<String, MissilePlan>, String> {
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    let mut out = BTreeMap::new();
    for (i, &name) in ROWS.iter().enumerate() {
        let Some(m) = rows.iter().find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case(name))) else {
            continue;
        };
        if let Ok(plan) = row_plan(read, &map, m, PACK_KEY_BASE + i as u32) {
            out.insert(name.to_ascii_lowercase(), plan);
        }
    }
    Ok(out)
}

/// Pack plans registered alongside `trap::pack_plans` so every boss death missile program is bound at start.
pub fn pack_plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    match build_plans(read) {
        Ok(map) => map.into_values().map(|p| (p.skill, Ok(p))).collect(),
        Err(e) => vec![(PACK_KEY_BASE, Err(e))],
    }
}

struct Active {
    start: std::time::Instant,
    units: Vec<(f32, EffectUnit)>,
    next: usize,
}

static QUEUE: Mutex<Vec<BossDeath>> = Mutex::new(Vec::new());
static ACTIVE: Mutex<Vec<Active>> = Mutex::new(Vec::new());
static PLANS: Mutex<Option<Result<Arc<BTreeMap<String, MissilePlan>>, String>>> = Mutex::new(None);

pub fn push_death(d: BossDeath) {
    if on() {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(d);
    }
}

pub fn reset() {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Deterministically resolves a subtile offset around `origin` onto a walkable floor point so falling
/// Worldstone ceiling stones and their paired floor shatter effects land on the chamber bridge/floor
/// instead of over open chasm/void.
pub fn resolve_landing_point(
    origin: [f32; 3],
    offset_subtiles: [f32; 2],
    walkable: Option<&dyn Fn(f32, f32) -> bool>,
    floor_at: Option<&dyn Fn(f32, f32) -> Option<f32>>,
) -> [f32; 3] {
    let check = |dx: f32, dz: f32| -> Option<[f32; 3]> {
        let x = origin[0] + dx * 2.0;
        let z = origin[2] + dz * 2.0;
        if walkable.is_some_and(|w| !w(x, z)) {
            return None;
        }
        let y = match floor_at {
            Some(f) => f(x, z)?,
            None => origin[1],
        };
        Some([x, y, z])
    };

    let [ox, oz] = offset_subtiles;
    if let Some(p) = check(ox, oz) {
        return p;
    }
    // Step radially inward first, then try 90-degree rotations around the boss origin so drops stay
    // distributed over walkable chamber floor without clustering on a single point.
    let rotations = [[ox, oz], [-oz, ox], [-ox, -oz], [oz, -ox]];
    for &scale in &[0.8f32, 0.6, 0.4, 0.25] {
        for &[rx, rz] in &rotations {
            if let Some(p) = check(rx * scale, rz * scale) {
                return p;
            }
        }
    }
    let y = floor_at.and_then(|f| f(origin[0], origin[2])).unwrap_or(origin[1]);
    [origin[0], y, origin[2]]
}

fn units_for(
    plans: &BTreeMap<String, MissilePlan>,
    origin: [f32; 3],
    d: &BossDeath,
    label: &str,
    walkable: Option<&dyn Fn(f32, f32) -> bool>,
    floor_at: Option<&dyn Fn(f32, f32) -> Option<f32>>,
) -> Vec<(f32, EffectUnit)> {
    let at = |o: [f32; 2]| [origin[0] + o[0] * 2.0, origin[1], origin[2] + o[1] * 2.0];
    let sched = schedule(d.kind, d.seed);
    let mut out = Vec::with_capacity(sched.spawns.len() + sched.skyfalls.len());
    for s in &sched.spawns {
        let Some(plan) = plans.get(&s.row.to_ascii_lowercase()) else { continue };
        let is_baal_debris = s.fall_height.is_some() || s.row.eq_ignore_ascii_case("baalfx tyreal debris break");
        let ground = if is_baal_debris {
            resolve_landing_point(origin, s.offset, walkable, floor_at)
        } else {
            at(s.offset)
        };
        let anchor = match s.fall_height {
            Some(h) => [ground[0], ground[1] + h, ground[2]],
            None => ground,
        };
        let mut u = fixed_unit(plan, anchor, format!("{label} {}", s.row));
        if let Some(frames) = s.life_frames {
            let f = frames.max(1) as f32;
            u.life_s = f / CLASSIC_HZ;
            u.missile_frames = Some((f, CLASSIC_HZ));
        }
        if let Some(drop_height) = s.fall_height {
            u.motion = Arc::new(VerticalFall { drop_height, fall_s: u.life_s });
            u.hide_at_end = true;
        } else if let Some(dir2) = s.dir {
            let dir3 = [dir2[0], 0.0, dir2[1]];
            let speed = if plan.speed_world_per_s > 0.0 { plan.speed_world_per_s } else { 16.0 };
            u.motion = Arc::new(Straight { dir: dir3, speed, range_s: u.life_s });
        }
        out.push((s.frame as f32 / CLASSIC_HZ, u));
    }
    for s in &sched.skyfalls {
        let Some(plan) = plans.get(&s.row.to_ascii_lowercase()) else { continue };
        let land = at(s.offset);
        let motion = s.skyfall.into_motion();
        let start = [land[0] + motion.start[0], land[1] + motion.start[1], land[2] + motion.start[2]];
        let frames = s.skyfall.frames.max(1) as f32;
        let mut u = fixed_unit(plan, start, format!("{label} {}", s.row));
        u.offset = [0.0; 3];
        u.life_s = frames / CLASSIC_HZ;
        u.missile_frames = Some((frames, CLASSIC_HZ));
        u.motion = Arc::new(motion);
        u.running_for_life = true;
        u.hide_at_end = true;
        out.push((s.frame as f32 / CLASSIC_HZ, u));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

fn death_plans(read: Read) -> Result<Arc<BTreeMap<String, MissilePlan>>, String> {
    let mut g = PLANS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| build_plans(read).map(Arc::new)).clone()
}

/// Builds the death plans with the cast plans, not at the first death on the frame thread.
pub(crate) fn prepare(read: Read) {
    if on() {
        let _ = death_plans(read);
    }
}

fn frame_inner(
    s: &mut super::super::ParticleStreamer,
    root_path: &std::path::Path,
    read: Read,
    walkable: Option<&dyn Fn(f32, f32) -> bool>,
    floor_at: Option<&dyn Fn(f32, f32) -> Option<f32>>,
) {
    let deaths: Vec<BossDeath> = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if deaths.is_empty() && active.is_empty() {
        return;
    }
    if !deaths.is_empty() {
        let plans = death_plans(read);
        if let Ok(plans) = plans {
            let grid = if walkable.is_none() { super::collision() } else { None };
            let grid_walk = |x: f32, z: f32| match grid.as_deref() {
                Some(g) => g.player_walkable_cell((x * 0.5).floor() as i64, (z * 0.5).floor() as i64),
                None => true,
            };
            let walk_cb: Option<&dyn Fn(f32, f32) -> bool> = match walkable {
                Some(w) => Some(w),
                None if grid.is_some() => Some(&grid_walk),
                None => None,
            };
            for d in deaths {
                let Some(origin) = server_pose(d.monster) else { continue };
                let label = format!("boss {:?} {}", d.kind, d.monster);
                let units = units_for(&plans, origin, &d, &label, walk_cb, floor_at);
                if !units.is_empty() {
                    active.push(Active { start: std::time::Instant::now(), units, next: 0 });
                }
            }
        }
    }
    for a in active.iter_mut() {
        let age = a.start.elapsed().as_secs_f32();
        while a.next < a.units.len() && a.units[a.next].0 <= age {
            let unit = a.units[a.next].1.clone();
            a.next += 1;
            if let Ok(fx) = crate::map_particles::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
                s.casts.push(fx);
            }
        }
    }
    active.retain(|a| a.next < a.units.len());
}

/// Frame hook called alongside `andariel::frame`: builds due boss death schedules and spawns ready units.
pub fn frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path, read: Read) {
    frame_inner(s, root_path, read, None, None);
}

/// Connected-client frame hook providing exact terrain floor height and walkability for falling debris placement.
pub fn frame_with_floor(
    s: &mut super::super::ParticleStreamer,
    root_path: &std::path::Path,
    floor_at: &dyn Fn(f32, f32) -> Option<f32>,
    walkable: &dyn Fn(f32, f32) -> bool,
) {
    let legacy = root_path.join(crate::map_particles::cast::EXTRACTED);
    let read = |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
    frame_inner(s, root_path, &read, Some(walkable), Some(floor_at));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_are_deterministic_and_non_empty() {
        for kind in [
            BossDeathKind::BloodRaven,
            BossDeathKind::Duriel,
            BossDeathKind::Mephisto,
            BossDeathKind::Baal,
            BossDeathKind::Shenk,
        ] {
            let a = schedule(kind, seed_for(42));
            let b = schedule(kind, seed_for(42));
            assert_eq!(a, b, "{kind:?}");
            assert!(!a.spawns.is_empty(), "{kind:?} spawns");
            assert!(!a.cues.is_empty(), "{kind:?} cues");
            for s in &a.spawns {
                assert!(ROWS.contains(&s.row), "{kind:?} missing packed row {}", s.row);
            }
            for s in &a.skyfalls {
                assert!(ROWS.contains(&s.row), "{kind:?} missing packed skyfall row {}", s.row);
            }
        }
        let br = schedule(BossDeathKind::BloodRaven, seed_for(1));
        assert!(br.spawns.iter().any(|s| s.row == "brdeathlightningbolt"));
        assert!(br.spawns.iter().any(|s| s.row == "brdeathspiritnu"));
        assert_eq!(br.loop_cue.map(|l| l.sound), Some("bloodraven_mist_loop"));

        let meph = schedule(BossDeathKind::Mephisto, seed_for(2));
        assert!(meph.spawns.iter().any(|s| s.row == "mephistoholebirth"));
        assert!(meph.spawns.iter().any(|s| s.row == "mephistofirewall"));
        assert!(meph.spawns.iter().any(|s| s.row == "mephistoexplosionbig"));

        let baal = schedule(BossDeathKind::Baal, seed_for(3));
        assert!(baal.spawns.iter().any(|s| s.row == "baalfx baal head appear"));
        assert!(baal.spawns.iter().any(|s| s.row == "baalfx baal head 1"));
        assert!(baal.spawns.iter().any(|s| s.row == "baalfx spirit 1"));

        let shenk = schedule(BossDeathKind::Shenk, seed_for(4));
        assert!(!shenk.skyfalls.is_empty(), "Shenk catapults must fall from the sky");
        assert!(shenk.skyfalls.iter().any(|s| s.row == "catapult meteor ball"));
        assert!(shenk.skyfalls.iter().any(|s| s.row == "catapult spike ball"));
        assert!(shenk.skyfalls.iter().any(|s| s.row == "catapult cold ball"));
        assert!(shenk.skyfalls.iter().any(|s| s.row == "catapult plague ball"));
        assert!(shenk.skyfalls.iter().any(|s| s.row == "catapultchargedball"));
        assert!(shenk.spawns.iter().any(|s| s.row == "meteorexplode"));
        assert!(shenk.spawns.iter().any(|s| s.row == "fireexplode"));
        assert!(shenk.spawns.iter().any(|s| s.row == "catapult spike explosion"));
        assert!(shenk.spawns.iter().any(|s| s.row == "catapult spike in air"));
        assert!(shenk.spawns.iter().any(|s| s.row == "catapult spike on ground"));
        assert!(shenk.spawns.iter().any(|s| s.row == "moltenboulder-flyingrocks"));
        assert!(shenk.spawns.iter().any(|s| s.row == "poisonpuff"));
        assert!(shenk.cues.iter().any(|c| c.sound == "sorceress_firebolt_impact_1"));
        assert!(shenk.cues.iter().any(|c| c.sound == "sandmaggotmama_goo_hit_1"));
        assert!(
            !shenk.cues.iter().any(|c| c.sound == "sandmaggotmama_goo_1"),
            "sandmaggotmama_goo_1 maps to none.flac and must not be scheduled"
        );
    }

    #[test]
    fn shenk_catapult_skyfall_starts_high_and_lands_at_ground_impact() {
        let sched = schedule(BossDeathKind::Shenk, seed_for(33));
        assert!(!sched.skyfalls.is_empty());
        for sf in &sched.skyfalls {
            let m = sf.skyfall.into_motion();
            assert!(m.start[1] > 35.0, "{} must start high above viewport: {:?}", sf.row, m.start);
            assert!(m.step[1] < -1.0, "{} must descend each 25 Hz frame: {:?}", sf.row, m.step);
            let t_end = sf.skyfall.frames as f32 / CLASSIC_HZ;
            let end_offset = m.offset(t_end);
            let final_y = m.start[1] + end_offset[1];
            let final_x = m.start[0] + end_offset[0];
            let final_z = m.start[2] + end_offset[2];
            assert!(final_y.abs() < 1e-3, "{} must land on ground plane, got y={final_y}", sf.row);
            assert!(final_x.abs() < 1e-3, "{} must land at target X, got x={final_x}", sf.row);
            assert!(final_z.abs() < 1e-3, "{} must land at target Z, got z={final_z}", sf.row);
            let hit = sf.frame + sf.skyfall.frames;
            assert!(
                sched.spawns.iter().any(|s| s.frame == hit && (s.offset[0] - sf.offset[0]).abs() < 1e-3 && (s.offset[1] - sf.offset[1]).abs() < 1e-3),
                "{} landing at frame {hit} {:?} must trigger a ground impact burst",
                sf.row,
                sf.offset
            );
        }
    }

    #[test]
    fn catapult_fall_programs_match_case_insensitively() {
        assert!(is_catapult_fall_program("data/hd/vfx/particles/missiles/meteor/VFX_Meteor_Catapult_Ball.particles"));
        assert!(is_catapult_fall_program("data/hd/vfx/particles/missiles/bighead_lightning_missile/bighead_lightning_missile.particles"));
        assert!(!is_catapult_fall_program("data/hd/vfx/particles/missiles/fire_ball/fire_ball.particles"));
    }

    #[test]
    fn duriel_rock_programs_match_case_insensitively() {
        assert!(is_duriel_rock_program("data/hd/vfx/particles/missiles/rock_large/Duriel_rock_large.particles"));
        assert!(is_duriel_rock_program("data/hd/vfx/particles/missiles/rock_small/Duriel_rock_small.particles"));
        assert!(!is_duriel_rock_program("data/hd/vfx/particles/missiles/fire_ball/fire_ball.particles"));
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn installed_boss_death_rows_resolve_to_particles() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let plans = build_plans(&read).expect("boss death plans");
        for &row in ROWS {
            assert!(plans.contains_key(&row.to_ascii_lowercase()), "missing installed boss death row {row}");
        }
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn duriel_death_rocks_bind_albedo_and_simulate_cleanly() {
        use crate::map_particles::cast::{missile_pack_options, new_instance};
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let plans = build_plans(&read).expect("boss death plans");
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let base_opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            ..Default::default()
        };
        for row in ["durieldeathrock", "durieldeathdebris"] {
            let plan = plans.get(row).unwrap_or_else(|| panic!("missing plan for {row}"));
            let spec = EffectSpec {
                key: format!("test_{row}"),
                source: plan.program.clone(),
                frames: 1,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: true,
                withhold_capsule_quads: false,
            };
            let opt = missile_pack_options(&spec, plan, base_opt.clone());
            assert!(
                crate::map_particles::standard_body::routed(&spec.source),
                "{row}: must route through standard_body so falling rocks render as PBR StandardMaterial models"
            );
            assert!(opt.omit_standard_mesh, "{row}: omit_standard_mesh must be enabled when standard_body is routed");
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {row}: {}", e.0));
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let bodies = crate::map_particles::standard_body::Bodies::find(
                &direct.program,
                |li, ri| direct.templates.iter().any(|t| t.convert.layer == li && t.convert.renderer == ri as u64),
                |p| game.contains(p),
            )
            .unwrap_or_else(|e| panic!("Bodies::find failed for {row}: {e}"))
            .unwrap_or_else(|| panic!("Bodies::find returned None for {row}"));
            assert_eq!(bodies.bodies.len(), 4, "{row}: expected 4 falling rock Standard bodies");
            let mut inst = new_instance(direct.program.clone(), spec.sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {row}: {}", e.0));
            let mut max_alive = 0usize;
            let mut max_poses = 0usize;
            for f in 0..40 {
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{row} tick {f} failed: {}", e.0));
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                max_alive = max_alive.max(alive);
                max_poses = max_poses.max(bodies.poses(&inst).len());
            }
            println!(
                "duriel {row}: particle_records={} bodies={} max_alive={max_alive} max_poses={max_poses}",
                eff.records.len(),
                bodies.bodies.len()
            );
            assert!(max_alive > 0, "{row}: expected live particles across 40 ticks");
            assert!(max_poses > 0, "{row}: expected live Standard rock model poses across 40 ticks");
        }
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn shenk_catapult_skyfall_and_impacts_bind_and_simulate_cleanly() {
        use crate::map_particles::cast::{missile_pack_options, new_instance};
        use crate::map_particles::castapi::EffectMotion;
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let plans = build_plans(&read).expect("boss death plans");
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let base_opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            ..Default::default()
        };
        let shenk_rows = [
            "catapult meteor ball",
            "catapult meteor fire",
            "moltenboulder-flyingrocks",
            "meteorexplode",
            "fireexplode",
            "catapult spike ball",
            "catapult spike explosion",
            "catapult spike in air",
            "catapult spike on ground",
            "catapult cold ball",
            "catapult cold explosion",
            "catapult plague ball",
            "catapult plague cloud",
            "poisonpuff",
            "catapultchargedball",
            "catapultchargedballbolt",
        ];
        let sf = Skyfall {
            frames: CATAPULT_FALL_FRAMES,
            fall_rate: CATAPULT_FALL_RATE,
            slide_x: CATAPULT_SLIDE_RATE,
            slide_z: 0,
        };
        let motion = sf.into_motion();
        for row in shenk_rows {
            let plan = plans.get(row).unwrap_or_else(|| panic!("missing plan for {row}"));
            let mut sim = InstanceConfig {
                seed: SeedPolicy::Native { root_word: 0 },
                slot_rule: SlotRule::ReferenceAddsSlot,
                ..Default::default()
            };
            crate::map_particles::hitend::impact_host(&plan.program, &mut sim);
            let spec = EffectSpec {
                key: format!("test_shenk_{row}"),
                source: plan.program.clone(),
                frames: 1,
                sim: sim.clone(),
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: false,
                withhold_capsule_quads: false,
            };
            let opt = missile_pack_options(&spec, plan, base_opt.clone());
            let opt = catapult_pack_options(plan, &spec, opt);
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {row}: {}", e.0));
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let mut inst = new_instance(direct.program.clone(), sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {row}: {}", e.0));
            let falling = is_catapult_fall_program(&plan.program);
            let mut max_alive = 0usize;
            for tick in 0..45 {
                if falling {
                    let t = tick as f32 / 60.0;
                    let (pos, _) = motion.path(t);
                    inst.set_owner_pose(pos, [0.0, 0.0, 0.0, 1.0]);
                    inst.set_owner_velocity(motion.step.map(|v| v * CLASSIC_HZ));
                }
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{row} tick {tick} failed: {}", e.0));
                let alive: usize = (0..inst.layer_count()).map(|l| inst.alive(l)).sum();
                max_alive = max_alive.max(alive);
            }
            // Also probe Overseer host_ints (`__a_MissileSourceType=1`, `__a_MissileSourceClass=479`) for diagnostics.
            let mut ov_sim = sim.clone();
            ov_sim.host_ints.push(("__a_MissileSourceType".into(), 1));
            ov_sim.host_ints.push(("__a_MissileSourceClass".into(), 479));
            let mut ov_inst = new_instance(direct.program.clone(), ov_sim)
                .unwrap_or_else(|e| panic!("overseer new_instance failed for {row}: {}", e.0));
            let mut ov_max_alive = 0usize;
            for tick in 0..45 {
                if falling {
                    let t = tick as f32 / 60.0;
                    let (pos, _) = motion.path(t);
                    ov_inst.set_owner_pose(pos, [0.0, 0.0, 0.0, 1.0]);
                    ov_inst.set_owner_velocity(motion.step.map(|v| v * CLASSIC_HZ));
                }
                ov_inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{row} ov tick {tick} failed: {}", e.0));
                let alive: usize = (0..ov_inst.layer_count()).map(|l| ov_inst.alive(l)).sum();
                ov_max_alive = ov_max_alive.max(alive);
            }
            println!(
                "shenk {row}: program={} records={} std_routed={} max_alive={max_alive} overseer_max_alive={ov_max_alive}",
                plan.program,
                eff.records.len(),
                crate::map_particles::standard_body::routed(&plan.program),
            );
            assert!(max_alive > 0, "{row}: expected live particles across 45 ticks");
        }
        // Verify units_for builds skyfall units starting high above ground with hide_at_end=true.
        let units = units_for(
            &plans,
            [100.0, 2.0, 200.0],
            &BossDeath { kind: BossDeathKind::Shenk, monster: 33, seed: seed_for(33) },
            "test Shenk",
            None,
            None,
        );
        let falling_units: Vec<_> = units.iter().filter(|(_, u)| u.hide_at_end && u.anchor[1] > 35.0).collect();
        assert!(!falling_units.is_empty(), "expected high-altitude skyfall EffectUnits for Shenk");
        assert!(falling_units.iter().all(|(_, u)| u.running_for_life && u.offset == [0.0; 3]));
    }

    #[test]
    fn baal_ceiling_debris_schedule_and_landing_physics() {
        use super::super::EffectMotion;

        let sched = schedule(BossDeathKind::Baal, seed_for(99));
        let falling: Vec<&SpawnItem> = sched.spawns.iter().filter(|s| s.fall_height.is_some()).collect();
        let breaks: Vec<&SpawnItem> = sched.spawns.iter().filter(|s| s.row == "baalfx tyreal debris break").collect();
        assert!(falling.len() >= 40, "expected continuous falling stones across quake and Tyrael arrival, got {}", falling.len());
        assert_eq!(falling.len(), breaks.len(), "each falling stone must pair with a floor break");

        for (rock, brk) in falling.iter().zip(breaks.iter()) {
            assert_eq!(rock.fall_height, Some(BAAL_DEBRIS_START_HEIGHT_HD));
            assert_eq!(rock.life_frames, Some(BAAL_DEBRIS_FALL_FRAMES));
            assert_eq!(brk.frame, rock.frame + BAAL_DEBRIS_FALL_FRAMES);
            assert_eq!(brk.offset, rock.offset);
            assert!(brk.fall_height.is_none());
        }
        assert!(falling.first().unwrap().frame == 45);
        assert!(falling.last().unwrap().frame >= 600, "stones should still fall near Tyrael's descent");

        let motion = VerticalFall { drop_height: BAAL_DEBRIS_START_HEIGHT_HD, fall_s: 1.0 };
        assert_eq!(motion.path(0.0).0, [0.0, 0.0, 0.0]);
        assert_eq!(motion.path(0.0).1, [0.0, -1.0, 0.0]);
        assert_eq!(motion.rotation_at(0.5), Some([0.0, 0.0, 0.0, 1.0]));
        assert!((motion.y_offset(0.5) + BAAL_DEBRIS_START_HEIGHT_HD * 0.5).abs() < 1e-4);
        assert!((motion.y_offset(1.0) + BAAL_DEBRIS_START_HEIGHT_HD).abs() < 1e-4);
        assert_eq!(motion.y_offset(1.5), motion.y_offset(1.0));
        assert!(motion.speed_at(0.5) > 20.0);
        assert_eq!(motion.speed_at(1.0), 0.0);

        // Chasm offset outside walkable bridge resolves deterministically onto walkable floor.
        let origin = [100.0, 4.0, 100.0];
        let walkable = |x: f32, z: f32| (x - 100.0).abs() <= 6.0 && (z - 100.0).abs() <= 6.0;
        let floor_at = |x: f32, z: f32| walkable(x, z).then_some(4.5);
        let land_a = resolve_landing_point(origin, [10.0, 0.0], Some(&walkable), Some(&floor_at));
        let land_b = resolve_landing_point(origin, [10.0, 0.0], Some(&walkable), Some(&floor_at));
        assert_eq!(land_a, land_b);
        assert!(walkable(land_a[0], land_a[2]), "resolved landing point must be walkable: {land_a:?}");
        assert_eq!(land_a[1], 4.5);
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn baal_ceiling_debris_falls_from_ceiling_to_floor() {
        use crate::map_particles::cast::{missile_pack_options, new_instance};
        use crate::prepared::packaging::{direct::DirectSession, EffectSpec, PackOptions};
        use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};

        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| format!("{rel}: {}", e.0));
        let plans = build_plans(&read).expect("boss death plans");
        let session = DirectSession::shared(std::path::Path::new(".")).expect("direct session");
        let base_opt = PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            ..Default::default()
        };
        let motion = VerticalFall {
            drop_height: BAAL_DEBRIS_START_HEIGHT_HD,
            fall_s: BAAL_DEBRIS_FALL_FRAMES as f32 / CLASSIC_HZ,
        };
        let floor_y = 2.0f32;
        let anchor_y = floor_y + BAAL_DEBRIS_START_HEIGHT_HD;

        for row in [
            "baalfx tyreal debris 1",
            "baalfx tyreal debris 2",
            "baalfx tyreal debris 3",
        ] {
            let plan = plans.get(row).unwrap_or_else(|| panic!("missing plan for {row}"));
            let spec = EffectSpec {
                key: format!("test_{row}"),
                source: plan.program.clone(),
                frames: 1,
                sim: InstanceConfig {
                    seed: SeedPolicy::Native { root_word: 0 },
                    slot_rule: SlotRule::ReferenceAddsSlot,
                    ..Default::default()
                },
                soft_ps: true,
                atlas_screen_aligned: false,
                lit: true,
                withhold_capsule_quads: false,
            };
            let opt = missile_pack_options(&spec, plan, base_opt.clone());
            assert!(crate::map_particles::standard_body::routed(&spec.source), "{row}: must route standard_body");
            let eff = crate::prepared::packaging::direct::bind_direct_effect_in(&session, &spec, &opt, None, "cast")
                .unwrap_or_else(|e| panic!("bind_direct_effect_in failed for {row}: {}", e.0));
            let direct = eff.direct_pvm.as_ref().expect("direct_pvm");
            let bodies = crate::map_particles::standard_body::Bodies::find(
                &direct.program,
                |li, ri| direct.templates.iter().any(|t| t.convert.layer == li && t.convert.renderer == ri as u64),
                |p| game.contains(p),
            )
            .unwrap_or_else(|e| panic!("Bodies::find failed for {row}: {e}"))
            .unwrap_or_else(|| panic!("Bodies::find returned None for {row}"));
            let mut inst = new_instance(direct.program.clone(), spec.sim.clone())
                .unwrap_or_else(|e| panic!("new_instance failed for {row}: {}", e.0));

            let mut ys: Vec<(usize, f32)> = Vec::new();
            for tick in 0..60 {
                let t = tick as f32 / 60.0;
                inst.set_owner_velocity([0.0, -BAAL_DEBRIS_START_HEIGHT_HD, 0.0]);
                inst.set_owner_pose([0.0, motion.y_offset(t), 0.0], [0.0, 0.0, 0.0, 1.0]);
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("{row} tick {tick} failed: {}", e.0));
                if let Some((_, pose)) = bodies.poses(&inst).first() {
                    ys.push((tick, anchor_y + pose.pos[1]));
                }
            }
            assert!(ys.len() >= 45, "{row}: expected live Standard rock across fall, got {} ticks", ys.len());
            let first_y = ys.first().unwrap().1;
            let mid_y = ys[ys.len() / 2].1;
            let last_y = ys.last().unwrap().1;
            println!("baal {row}: ticks={} first_y={first_y:.2} mid_y={mid_y:.2} last_y={last_y:.2}", ys.len());
            assert!(first_y > floor_y + 20.0, "{row}: must start high above floor (got {first_y})");
            assert!(mid_y < first_y - 6.0 && mid_y > last_y + 6.0, "{row}: must visibly drop through mid-air ({first_y} -> {mid_y} -> {last_y})");
            assert!(last_y < floor_y + 4.0, "{row}: must reach chamber floor by end of fall (got {last_y})");
        }
    }
}
