//! Live classic Diablo II 2D legacy world view for `d2r-render`.

mod overlays;
mod tables;

use std::collections::HashMap;
use std::sync::Arc;

use d2r_assets::gamefiles::{self, GameFiles};
use d2r_legacy::blit::{LegacyAspectMode, LegacyBlitPass, LegacyEmulation};
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::cof::{classic_dir_to_dcc, Cof, Component, CompositeActor};
use d2r_legacy::dc6::Dc6;
use d2r_legacy::dcc::Dcc;
use d2r_legacy::dt1::{select_lvltype_dt1s, Dt1Library};
use d2r_legacy::palette::{PalShift, Pl2};
use d2r_legacy::renderer::{
    iso_unproject, LegacyActor, LegacyActorSprite, LegacyBlendMode, LegacyLight, LegacyMissile,
    LegacyMissileSprite, LegacyOverlay, LegacyOverlaySprite, LegacyRenderConfig, LegacyRenderer,
    LegacyTileMap, LegacyVideoOptions, LegacyViewport,
};
use d2r_map::environment::{GameClock, TimeOfDay};
use d2r_map::generation::outdoor_official::out_room_dt1_mask;
use d2r_map::placement::MapPlan;

pub use overlays::{LegacyOverlayInput, LegacyOverlayTracker};
pub use tables::object_mode_code;

use crate::world_host::campfire::{self, EnvObjects};
use tables::{ClassicObjectDef, ClassicObjectMode, ClassicTables};

/// Classic hero animation mode mapped from client locomotion / cast / life state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LegacyHeroMode {
    #[default]
    TownNeutral,
    Neutral,
    Walk,
    Run,
    Attack,
    Cast,
    Death,
    Dead,
}

impl LegacyHeroMode {
    pub const fn code(self) -> &'static str {
        match self {
            Self::TownNeutral => "tn",
            Self::Neutral => "nu",
            Self::Walk => "wl",
            Self::Run => "rn",
            Self::Attack => "a1",
            Self::Cast => "sc",
            Self::Death => "dt",
            Self::Dead => "dd",
        }
    }
}

/// Live local hero state supplied per frame by the client.
#[derive(Clone, Debug, Default)]
pub struct LegacyHeroInput {
    pub class: u8,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub mode: LegacyHeroMode,
    pub weapon_class: String,
    pub equipment: Vec<(Component, String)>,
    pub component_colors: Vec<(Component, u8)>,
    pub anim_time_s: f32,
}

/// Live monster or town NPC state supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyMonsterInput {
    pub supplier_key: u64,
    pub class_id: u32,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub mode: u8,
    pub anim_time_s: f32,
    pub palshift: Option<usize>,
    pub selected: bool,
    pub is_npc: bool,
}

/// Live world object state supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyObjectInput {
    pub supplier_key: u64,
    pub objects_record: i32,
    pub subtile: [f32; 2],
    pub mode: u8,
    pub anim_time_s: f32,
    pub selected: bool,
}

/// Live ground item supplied per frame.
#[derive(Clone, Debug, Default)]
pub struct LegacyGroundItemInput {
    pub supplier_key: u64,
    pub code: String,
    pub subtile: [f32; 2],
    pub is_gold: bool,
    pub quality: Option<u8>,
    pub quality_row: Option<u32>,
    pub transform_color: Option<u8>,
}

/// Live other-player unit supplied per frame.
#[derive(Clone, Debug, Default)]
pub struct LegacyOtherPlayerInput {
    pub player_id: u32,
    pub class: u8,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub mode: LegacyHeroMode,
    pub weapon_class: String,
    pub equipment: Vec<(Component, String)>,
    pub component_colors: Vec<(Component, u8)>,
    pub anim_time_s: f32,
}

/// Live classic 2D missile or spell projectile supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyMissileInput {
    pub missile_id: u16,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub anim_time_s: f32,
    pub z_px: i32,
}

/// Complete per-frame live input to [`LegacyWorldView::render_and_present`].
#[derive(Clone, Debug, Default)]
pub struct LegacyFrameInput {
    pub act: u8,
    pub level_id: Option<u16>,
    pub camera_subtile: [f32; 2],
    pub time_s: f32,
    pub hero: Option<LegacyHeroInput>,
    pub monsters: Vec<LegacyMonsterInput>,
    pub objects: Vec<LegacyObjectInput>,
    pub ground_items: Vec<LegacyGroundItemInput>,
    pub other_players: Vec<LegacyOtherPlayerInput>,
    pub missiles: Vec<LegacyMissileInput>,
    pub overlays: Vec<LegacyOverlayInput>,
}

/// Presented classic viewport bounds and logical reference dimensions for UI alignment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyUiViewport {
    pub rect: [f32; 4],
    pub ref_size: [f32; 2],
    pub aspect: LegacyAspectMode,
}

impl LegacyUiViewport {
    pub fn from_viewport(viewport: &LegacyViewport) -> Self {
        Self {
            rect: viewport.present_rect(),
            ref_size: viewport.logical_ref_size(),
            aspect: viewport.aspect,
        }
    }
}

/// Screen-space interactive picking bounds and anchors produced by one Legacy frame.
#[derive(Clone, Debug)]
pub struct LegacyFrameOutput {
    pub viewport: LegacyViewport,
    pub ui_viewport: LegacyUiViewport,
    pub unit_bounds: Vec<(u64, [f32; 4])>,
    pub unit_name_anchors: Vec<(u64, [f32; 2])>,
    pub object_bounds: Vec<(u64, [f32; 4])>,
    pub object_roots: Vec<(u64, [f32; 2])>,
    pub stash_root: Option<(u64, [f32; 2])>,
    pub item_bounds: Vec<(u64, [f32; 4])>,
    pub player_bounds: Vec<(u32, [f32; 4])>,
}

#[derive(Clone, Debug)]
enum CachedSprite {
    Dcc(Arc<Dcc>),
    Dc6(Arc<Dc6>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CompositeCacheKey {
    category: &'static str,
    token: String,
    mode: String,
    weapon_class: String,
    equip_sig: String,
    palshift: Option<usize>,
    exact_only: bool,
}

#[derive(Clone, Debug)]
struct PresetAmbientObject {
    subtile: [f32; 2],
    objects_record: i32,
    env_class: Option<&'static str>,
    base_mode: u8,
    token: String,
    additive: bool,
    x_offset: i32,
    y_offset: i32,
}

/// Resolves the classic 2-character hero class token (`am`, `so`, `ne`, `pa`, `ba`, `dz`, `ai`).
pub fn hero_class_token(class: u8) -> &'static str {
    match class {
        0 => "am",
        1 => "so",
        2 => "ne",
        3 => "pa",
        4 => "ba",
        5 => "dz",
        6 => "ai",
        _ => "ne",
    }
}

/// Resolves default classic weapon class and starting equipment codes for a hero class.
pub fn hero_default_weapon(class: u8) -> (&'static str, &'static [(Component, &'static str)]) {
    match class {
        1 => ("stf", &[(Component::Rh, "sst")]),
        3 => ("1hs", &[(Component::Rh, "ssd"), (Component::Sh, "buc")]),
        4 => ("1hs", &[(Component::Rh, "hax")]),
        _ => ("hth", &[]),
    }
}

/// Maps `monmode.txt` row (`0..=15`) to its 2-character classic COF mode code.
pub fn monmode_code(mode: u8) -> &'static str {
    match mode {
        0 => "dt",
        1 => "nu",
        2 => "wl",
        3 => "gh",
        4 => "a1",
        5 => "a2",
        6 => "bl",
        7 => "sc",
        8 => "s1",
        9 => "s2",
        10 => "s3",
        11 => "s4",
        12 => "dd",
        13 => "kb",
        14 => "sq",
        15 => "rn",
        _ => "nu",
    }
}

fn advance_hero_frame(mode: LegacyHeroMode, anim_time_s: f32, fps: f32, fpd: usize) -> usize {
    let fpd = fpd.max(1);
    match mode {
        LegacyHeroMode::Dead => fpd.saturating_sub(1),
        LegacyHeroMode::Death => ((anim_time_s.max(0.0) * fps) as usize).min(fpd - 1),
        _ => ((anim_time_s.max(0.0) * fps) as usize) % fpd,
    }
}

fn advance_object_frame(
    mode_def: ClassicObjectMode,
    anim_time_s: f32,
    fallback_fps: f32,
    fpd: usize,
) -> usize {
    let fpd = fpd.max(1);
    let start = mode_def.start.min(fpd - 1);
    let fps = match mode_def.frame_delta {
        Some(0) => 0.0,
        Some(delta) => 25.0 * (delta as f32) / 256.0,
        None => fallback_fps,
    };
    if fps <= 0.0 {
        return start;
    }
    let step = (anim_time_s.max(0.0) * fps) as usize;
    if mode_def.cycle_anim {
        (start + step) % fpd
    } else {
        (start + step).min(fpd - 1)
    }
}

fn apply_pixel_offset(subtile: [f32; 2], x_offset: i32, y_offset: i32) -> (f32, f32) {
    if x_offset == 0 && y_offset == 0 {
        return (subtile[0], subtile[1]);
    }
    let (dx, dy) = iso_unproject(x_offset as f32, y_offset as f32);
    (subtile[0] + dx, subtile[1] + dy)
}

fn resolve_anim_timing_from(animdata: &d2r_legacy::animdata::AnimData, cof_key: &str, cof: &Cof) -> (f32, usize) {
    let cof_fpd = cof.frames_per_direction.max(1);
    if let Some(rec) = animdata.get(cof_key) {
        let fps = rec.fps();
        if fps > 0.0 {
            let fpd = if rec.frames_per_dir > 0 {
                (rec.frames_per_dir as usize).min(cof_fpd)
            } else {
                cof_fpd
            };
            return (fps, fpd);
        }
    }
    (cof.fps(), cof_fpd)
}

fn effective_monster_palshift(rank_palshift: Option<usize>, trans_lvl: u8) -> Option<usize> {
    rank_palshift.or_else(|| (trans_lvl > 0).then_some(usize::from(trans_lvl)))
}

fn parse_clock_start(raw: Option<&str>) -> Option<(TimeOfDay, f64)> {
    let v = raw?;
    let (t, f) = v.trim().split_once(',')?;
    Some((
        TimeOfDay::parse(t.trim()).ok()?,
        f.trim().parse::<f64>().ok().filter(|x| x.is_finite())?,
    ))
}

fn clock_start_from_env() -> Option<(TimeOfDay, f64)> {
    parse_clock_start(std::env::var("D2R_CLOCK_START").ok().as_deref())
}

fn env_effect_class(class: Option<&str>, token: &str) -> Option<&'static str> {
    if let Some(c) = class {
        if let Some(&(env_cls, _, _)) = campfire::ENV_EFFECT_OBJECTS
            .iter()
            .find(|&&(env_cls, _, _)| env_cls.eq_ignore_ascii_case(c))
        {
            return Some(env_cls);
        }
    }
    if token == "rb" {
        return Some("RogueBonfire");
    }
    None
}

fn is_preset_ambient_token(token: &str) -> bool {
    matches!(
        token,
        "rb" | "fl" | "fc" | "bf" | "br" | "to" | "t1" | "t2" | "fx" | "fy" | "fz" | "fb" | "jt"
    )
}

fn preset_ambient_base_mode(token: &str, obj_def: &ClassicObjectDef) -> u8 {
    // InitFn 8 torches/braziers and InitFn 22 fires spawn Opened (mode 2) when Lit0 is zero.
    if matches!(token, "to" | "br" | "fb" | "jt" | "fx" | "fy" | "fz")
        && obj_def.light_diameter_for_mode(0) <= 0.0
        && obj_def.light_diameter_for_mode(2) > 0.0
    {
        2
    } else {
        0
    }
}

fn resolve_ambient_object_mode(
    env_class: Option<&str>,
    base_mode: u8,
    env_objects: &EnvObjects,
) -> u8 {
    if let Some(cls) = env_class {
        if let Some(m) = env_objects.mode(cls) {
            return m as u8;
        }
    }
    base_mode
}

fn advance_env_clock(clock: &mut GameClock, env_objects: &mut EnvObjects, dt: f64) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    let mut rem = dt.min(86_400.0);
    while rem > 0.0 {
        let step = rem.min(1.0);
        clock.advance(step);
        let _ = env_objects.step(clock, step);
        rem -= step;
    }
}

struct LegacyPresentationState {
    renderer: LegacyRenderer,
    emulation: LegacyEmulation,
    widescreen: bool,
    aspect: LegacyAspectMode,
    aspect_override: Option<LegacyAspectMode>,
}

impl LegacyPresentationState {
    fn from_options(options: &LegacyVideoOptions) -> Self {
        let clamped = options.clone().clamped();
        Self {
            renderer: LegacyRenderer::new(LegacyRenderConfig::from_options(&clamped)),
            emulation: LegacyEmulation::from_option_str(&clamped.emulation),
            widescreen: clamped.widescreen,
            aspect: LegacyAspectMode::resolve(clamped.widescreen),
            aspect_override: None,
        }
    }

    fn apply_options(&mut self, options: &LegacyVideoOptions) {
        let clamped = options.clone().clamped();
        self.renderer
            .set_config(LegacyRenderConfig::from_options(&clamped));
        self.emulation = LegacyEmulation::from_option_str(&clamped.emulation);
        self.widescreen = clamped.widescreen;
        self.aspect = self
            .aspect_override
            .unwrap_or_else(|| LegacyAspectMode::resolve(clamped.widescreen));
    }

    fn set_aspect(&mut self, aspect: LegacyAspectMode) {
        self.aspect = aspect;
        self.aspect_override = Some(aspect);
    }

    fn clear_aspect_override(&mut self) {
        self.aspect_override = None;
        self.aspect = LegacyAspectMode::resolve(self.widescreen);
    }

    fn viewport_for(&self, dst_size: (u32, u32), camera_subtile: [f32; 2]) -> LegacyViewport {
        let src_size = self
            .renderer
            .config()
            .resolution
            .effective_size(dst_size, self.aspect);
        LegacyViewport::new(
            src_size,
            dst_size,
            self.aspect,
            (camera_subtile[0], camera_subtile[1]),
        )
    }
}

/// Live classic Diablo II 2D world renderer and GPU presentation owner.
pub struct LegacyWorldView {
    gamefiles: &'static GameFiles,
    cache: Arc<LegacyAssetCache>,
    tables: ClassicTables,
    dt1_libraries: HashMap<(u32, u32), Arc<Dt1Library>>,
    composites: HashMap<CompositeCacheKey, Option<(CompositeActor, String)>>,
    sprites: HashMap<String, Option<CachedSprite>>,
    item_palshifts: HashMap<(u8, u8), Arc<PalShift>>,
    tile_map: LegacyTileMap,
    preset_lights: Vec<LegacyLight>,
    preset_ambient_objects: Vec<PresetAmbientObject>,
    env_clock: GameClock,
    env_objects: EnvObjects,
    last_env_time_s: f64,
    loaded_plan_id: usize,
    loaded_act: Option<u8>,
    pl2: Option<Arc<Pl2>>,
    presentation: LegacyPresentationState,
    blit: Option<(wgpu::TextureFormat, LegacyBlitPass)>,
    last_viewport: Option<LegacyViewport>,
    last_ui_viewport: Option<LegacyUiViewport>,
}

impl LegacyWorldView {
    /// Initializes a live legacy world view backed by the active installed D2R `GameFiles`.
    pub fn open(options: &LegacyVideoOptions) -> Result<Self, String> {
        let gf = gamefiles::active()
            .or_else(|| gamefiles::init_from_env().ok().flatten())
            .ok_or_else(|| "D2R game files are not initialized for legacy 2D rendering".to_owned())?;
        let tables = ClassicTables::load(gf);
        let presentation = LegacyPresentationState::from_options(options);
        let clock_start = clock_start_from_env();
        let env_clock = campfire::start_clock(clock_start);
        let env_objects = EnvObjects::new(clock_start);
        Ok(Self {
            gamefiles: gf,
            cache: Arc::new(LegacyAssetCache::new()),
            tables,
            dt1_libraries: HashMap::new(),
            composites: HashMap::new(),
            sprites: HashMap::new(),
            item_palshifts: HashMap::new(),
            tile_map: LegacyTileMap::new(),
            preset_lights: Vec::new(),
            preset_ambient_objects: Vec::new(),
            env_clock,
            env_objects,
            last_env_time_s: 0.0,
            loaded_plan_id: 0,
            loaded_act: None,
            pl2: None,
            presentation,
            blit: None,
            last_viewport: None,
            last_ui_viewport: None,
        })
    }

    /// Applies updated `LegacyVideoOptions` live on the next frame with zero reload.
    pub fn apply_options(&mut self, options: &LegacyVideoOptions) {
        self.presentation.apply_options(options);
    }

    /// Overrides the active presentation aspect mode (`Pillarbox4x3` or `WidescreenFit`).
    pub fn set_aspect(&mut self, aspect: LegacyAspectMode) {
        self.presentation.set_aspect(aspect);
    }

    /// Clears any explicit aspect override and re-resolves from the active video options.
    pub fn clear_aspect_override(&mut self) {
        self.presentation.clear_aspect_override();
    }

    /// Returns the active presentation aspect mode.
    pub fn aspect(&self) -> LegacyAspectMode {
        self.presentation.aspect
    }

    /// Returns the most recently presented [`LegacyViewport`] for interactive 2D cursor picking.
    pub fn last_viewport(&self) -> Option<LegacyViewport> {
        self.last_viewport
    }

    /// Returns the most recently presented [`LegacyUiViewport`] for UI alignment.
    pub fn last_ui_viewport(&self) -> Option<LegacyUiViewport> {
        self.last_ui_viewport
    }

    /// Computes a [`LegacyViewport`] for the active classic resolution and given swapchain extent.
    pub fn viewport_for(&self, dst_size: (u32, u32), camera_subtile: [f32; 2]) -> LegacyViewport {
        self.presentation.viewport_for(dst_size, camera_subtile)
    }

    /// Resolves a skill id to its primary classic missile id from `skills.txt` / `missiles.txt`.
    pub fn missile_for_skill(&self, skill_id: u16) -> Option<u16> {
        self.tables.skills_missile.get(&skill_id).copied()
    }

    /// Resolves equipped `(body_loc, item_code)` pairs into classic `(weapon_class, component_codes)`.
    pub fn resolve_classic_worn_equipment(
        &self,
        class_id: u8,
        items: &[(u8, String)],
    ) -> (String, Vec<(Component, String)>) {
        self.tables.resolve_classic_worn_equipment(class_id, items)
    }

    /// Resolves a `colors.txt` code (e.g. `"cred"`, `"dpur"`) to its classic `0..=20` index.
    pub fn color_index(&self, code: &str) -> Option<u8> {
        self.tables.color_index(code)
    }

    /// Computes the playback duration in seconds for a classic `overlay.txt` id, if its sprite exists.
    pub fn overlay_duration_s(&mut self, overlay_id: u32) -> Option<f32> {
        let def = self.tables.overlays.get(&overlay_id)?.clone();
        let sprite = self.resolve_overlay_sprite(&def.filename)?;
        let fpd = match sprite {
            CachedSprite::Dcc(dcc) => dcc.frames_per_direction as usize,
            CachedSprite::Dc6(dc6) => dc6.frames_per_direction as usize,
        }
        .max(1);
        (def.fps > 0.0).then_some(fpd as f32 / def.fps)
    }

    /// Number of tiles currently indexed in the spatially-chunked tile map.
    pub fn loaded_tile_count(&self) -> usize {
        self.tile_map.tile_count()
    }

    fn resolve_anim_timing(&self, cof_key: &str, cof: &Cof) -> (f32, usize) {
        resolve_anim_timing_from(&self.tables.animdata, cof_key, cof)
    }

    fn resolve_item_color_map(&self, pl2: &Pl2, color_idx: u8) -> Option<[u8; 256]> {
        let idx = usize::from(color_idx);
        self.tables
            .item_colormaps
            .as_ref()
            .and_then(|table| table.get(idx))
            .or_else(|| pl2.item_transform_map(idx))
            .copied()
    }

    fn apply_component_colors(
        &mut self,
        comp: &mut CompositeActor,
        act: u8,
        pl2: &Pl2,
        colors: &[(Component, u8)],
    ) {
        let act_clamped = act.min(4);
        for &(slot, color_idx) in colors {
            let key = (act_clamped, color_idx);
            let ps = if let Some(existing) = self.item_palshifts.get(&key) {
                Arc::clone(existing)
            } else if let Some(table) = self.resolve_item_color_map(pl2, color_idx) {
                let arc = Arc::new(PalShift {
                    tables: vec![table],
                });
                self.item_palshifts.insert(key, Arc::clone(&arc));
                arc
            } else {
                continue;
            };
            comp.set_layer_palshift(slot, ps, 0);
        }
    }

    fn ensure_act_palette(&mut self, act: u8) -> Result<Arc<Pl2>, String> {
        let act_clamped = act.min(4);
        if self.loaded_act == Some(act_clamped) {
            if let Some(pl2) = &self.pl2 {
                return Ok(Arc::clone(pl2));
            }
        }
        let path = format!("data/global/palette/act{}/pal.pl2", act_clamped + 1);
        let pl2 = self
            .cache
            .load_pl2(self.gamefiles, &path)
            .map_err(|e| format!("legacy palette {path}: {e}"))?;
        self.loaded_act = Some(act_clamped);
        self.pl2 = Some(Arc::clone(&pl2));
        Ok(pl2)
    }

    fn dt1_library(&mut self, level_type: u32, dt1_mask: u32) -> Arc<Dt1Library> {
        let key = (level_type, dt1_mask);
        if let Some(lib) = self.dt1_libraries.get(&key) {
            return Arc::clone(lib);
        }
        let mut lib = Dt1Library::new();
        let mut paths = select_lvltype_dt1s(&self.tables.lvltypes, level_type, dt1_mask);
        if paths.is_empty() && dt1_mask != 0 {
            paths = select_lvltype_dt1s(&self.tables.lvltypes, level_type, 0);
        }
        for path in paths {
            if self.cache.is_known_missing(&path) {
                continue;
            }
            if !self.gamefiles.contains(&path) {
                self.cache.mark_missing(&path);
                continue;
            }
            if let Ok(dt1) = self.cache.load_dt1(self.gamefiles, &path) {
                lib.add_dt1(dt1);
            }
        }
        let arc = Arc::new(lib);
        self.dt1_libraries.insert(key, Arc::clone(&arc));
        arc
    }

    /// Syncs the spatially-chunked tile map against the engine's currently open `MapPlan`.
    pub fn sync_active_plan(&mut self) {
        let pid = crate::world_host::generated::plan_id();
        if pid == 0 || pid == self.loaded_plan_id {
            return;
        }
        let plan_opt = crate::world_host::generated::with_plan(|plan| plan.clone());
        let plan_levels = crate::world_host::generated::plan_levels();
        if let Some(plan) = plan_opt {
            self.load_map_plan(&plan, plan_levels);
            self.loaded_plan_id = pid;
        }
    }

    /// Loads every preset DS1 room and wilderness outdoor room of `plan` into the spatial chunk store.
    pub fn load_map_plan(&mut self, plan: &MapPlan, plan_levels: &[(String, [i64; 4])]) {
        let t0 = std::time::Instant::now();
        self.tile_map.clear();
        self.preset_lights.clear();
        self.preset_ambient_objects.clear();

        let origin = plan.origin_tiles;
        let default_ltype = plan
            .level_type
            .map(|v| v.max(1) as u32)
            .or_else(|| self.tables.levels.get(&plan.level).map(|l| l.level_type))
            .unwrap_or(1);
        let base_seed = u64::from(plan.map_seed.unwrap_or(plan.seed));

        let level_rects: Vec<([i64; 4], u32)> = plan_levels
            .iter()
            .filter_map(|(name, r)| {
                let lid = *self.tables.levels_by_name.get(name)?;
                let info = self.tables.levels.get(&lid)?;
                Some((*r, info.level_type))
            })
            .collect();
        let level_type_at = |plan_tx: i32, plan_ty: i32| -> u32 {
            for &(r, lt) in &level_rects {
                if (plan_tx as i64) >= r[0]
                    && (plan_tx as i64) < r[0] + r[2]
                    && (plan_ty as i64) >= r[1]
                    && (plan_ty as i64) < r[1] + r[3]
                {
                    return lt;
                }
            }
            default_ltype
        };

        for (piece_idx, piece) in plan.pieces.iter().enumerate() {
            let def = u32::from(piece.def);
            let Some(entry) = self.tables.lvlprest.get(&def).cloned() else {
                continue;
            };
            let Some(ds1_path) = entry.files.get(usize::from(piece.file)).and_then(|o| o.clone()) else {
                continue;
            };
            if self.cache.is_known_missing(&ds1_path) {
                continue;
            }
            if !self.gamefiles.contains(&ds1_path) {
                self.cache.mark_missing(&ds1_path);
                continue;
            }
            let Ok(room) = self.cache.load_ds1(self.gamefiles, &ds1_path) else {
                continue;
            };
            let [px, py] = piece.tile_origin();
            let ltype = piece
                .level_type
                .map(|v| v.max(1) as u32)
                .or_else(|| {
                    piece
                        .level_id
                        .and_then(|id| self.tables.levels.get(&id))
                        .map(|info| info.level_type)
                })
                .unwrap_or_else(|| level_type_at(px, py));
            let lib = self.dt1_library(ltype, entry.dt1_mask);
            let seed = base_seed ^ (piece_idx as u64).wrapping_mul(0x9E37_79B9);
            self.tile_map
                .add_ds1_room(&room, &lib, origin[0] + px, origin[1] + py, seed);
        }

        for (ri, room) in plan.wild.rooms.iter().enumerate() {
            if room.floor.len() != 81 || room.wall.len() != 81 || room.tile_type.len() != 81 {
                continue;
            }
            let plan_ox = room.x * 8;
            let plan_oy = room.y * 8;
            let ltype = level_type_at(plan_ox, plan_oy);
            let dt1_mask = room
                .dt1_mask
                .unwrap_or_else(|| out_room_dt1_mask(ltype as i32));
            let lib = self.dt1_library(ltype, dt1_mask);
            let seed = base_seed
                ^ u64::from(room.init_seed)
                ^ (ri as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);

            for z in 0..8usize {
                for x in 0..8usize {
                    let idx = z * 9 + x;
                    let act_tx = origin[0] + plan_ox + x as i32;
                    let act_ty = origin[1] + plan_oy + z as i32;
                    let floor_word = room.floor[idx];
                    if (floor_word & 2) != 0 {
                        self.tile_map
                            .add_packed_tile(act_tx, act_ty, 0, floor_word, &lib, seed);
                    }
                    let wall_word = room.wall[idx];
                    if (wall_word & 0xFF) != 0 {
                        let ori = room.tile_type[idx] as i32;
                        if ori != 0 {
                            self.tile_map
                                .add_packed_tile(act_tx, act_ty, ori, wall_word, &lib, seed);
                        }
                    }
                }
            }
        }

        for unit in &plan.preset_units {
            if unit.unit_type != 2 {
                continue;
            }
            let Some(rec) = unit.objects_record else {
                continue;
            };
            let Some(obj_def) = self.tables.objects.get(&rec) else {
                continue;
            };
            let act_sx = (origin[0] * 5 + unit.subtile[0]) as f32;
            let act_sy = (origin[1] * 5 + unit.subtile[1]) as f32;
            let env_class = env_effect_class(unit.class.as_deref(), &obj_def.token);
            if env_class.is_some() || is_preset_ambient_token(&obj_def.token) {
                let base_mode = preset_ambient_base_mode(&obj_def.token, obj_def);
                self.preset_ambient_objects.push(PresetAmbientObject {
                    subtile: [act_sx, act_sy],
                    objects_record: rec,
                    env_class,
                    base_mode,
                    token: obj_def.token.clone(),
                    additive: obj_def.additive,
                    x_offset: obj_def.x_offset,
                    y_offset: obj_def.y_offset,
                });
                continue;
            }
            let light_d = obj_def.light_diameter_for_mode(0);
            if light_d > 0.0 {
                self.preset_lights.push(LegacyLight {
                    world_x: act_sx,
                    world_y: act_sy,
                    radius_subtiles: (light_d * 0.9).clamp(6.0, 24.0),
                    intensity: 0.95,
                    tint_rgb: obj_def.light_rgb,
                });
            }
        }

        eprintln!(
            "d2r-legacy: loaded plan level={} act={} ({} pieces, {} wild rooms -> {} tiles in {} chunks, {} preset lights) in {:.1} ms",
            plan.level,
            plan.act + 1,
            plan.pieces.len(),
            plan.wild.rooms.len(),
            self.tile_map.tile_count(),
            self.tile_map.chunk_count(),
            self.preset_lights.len(),
            t0.elapsed().as_secs_f64() * 1e3,
        );
    }

    fn load_composite_cached(
        &mut self,
        category: &'static str,
        token: &str,
        mode: &str,
        weapon_class: &str,
        equipment: &[(Component, String)],
        palshift: Option<usize>,
        exact_only: bool,
    ) -> Option<(CompositeActor, String)> {
        let mut equip_sig = String::new();
        for (c, code) in equipment {
            equip_sig.push_str(c.code());
            equip_sig.push(':');
            equip_sig.push_str(code);
            equip_sig.push(';');
        }
        let key = CompositeCacheKey {
            category,
            token: token.to_ascii_lowercase(),
            mode: mode.to_ascii_lowercase(),
            weapon_class: weapon_class.to_ascii_lowercase(),
            equip_sig,
            palshift,
            exact_only,
        };
        if let Some(cached) = self.composites.get(&key) {
            return cached.clone();
        }
        let loaded = self.load_composite_uncached(
            category,
            &key.token,
            &key.mode,
            &key.weapon_class,
            equipment,
            palshift,
            exact_only,
        );
        self.composites.insert(key, loaded.clone());
        loaded
    }

    #[allow(clippy::too_many_arguments)]
    fn load_composite_uncached(
        &self,
        category: &str,
        token: &str,
        mode: &str,
        weapon_class: &str,
        equipment: &[(Component, String)],
        palshift: Option<usize>,
        exact_only: bool,
    ) -> Option<(CompositeActor, String)> {
        let all_candidates: [(&str, &str); 5] = [
            (mode, weapon_class),
            (mode, "hth"),
            ("nu", weapon_class),
            ("nu", "hth"),
            ("tn", "hth"),
        ];
        let candidates = if exact_only {
            &all_candidates[..1]
        } else {
            &all_candidates[..]
        };
        let mut resolved = None;
        for &(md, wc) in candidates {
            let cof_path = format!("data/global/{category}/{token}/cof/{token}{md}{wc}.cof");
            if self.cache.is_known_missing(&cof_path) {
                continue;
            }
            if !self.gamefiles.contains(&cof_path) {
                self.cache.mark_missing(&cof_path);
                continue;
            }
            if let Ok(cof) = self.cache.load_cof(self.gamefiles, &cof_path) {
                resolved = Some((cof, md, wc));
                break;
            }
        }
        let (cof, md, wc) = resolved?;
        let cof_key = format!("{token}{md}{wc}");
        let mut actor = CompositeActor::new(Arc::clone(&cof));

        for layer in &cof.layers {
            let requested = equipment
                .iter()
                .find(|(c, _)| *c == layer.component)
                .map(|(_, code)| code.as_str())
                .unwrap_or("lit");
            let comp_code = layer.component.code();
            let layer_wc = if layer.weapon_class.is_empty() {
                wc
            } else {
                layer.weapon_class.as_str()
            };
            let try_codes: [&str; 2] = if requested.eq_ignore_ascii_case("lit") {
                ["lit", ""]
            } else {
                [requested, "lit"]
            };
            for equip_code in try_codes {
                if equip_code.is_empty() {
                    continue;
                }
                let dcc_path = format!(
                    "data/global/{category}/{token}/{comp_code}/{token}{comp_code}{equip_code}{md}{layer_wc}.dcc"
                );
                if self.cache.is_known_missing(&dcc_path) {
                    continue;
                }
                if !self.gamefiles.contains(&dcc_path) {
                    self.cache.mark_missing(&dcc_path);
                    continue;
                }
                if let Ok(dcc) = self.cache.load_dcc(self.gamefiles, &dcc_path) {
                    actor.set_component(layer.component, dcc);
                    break;
                }
            }
        }

        if actor.attached_layer_count() == 0 {
            return None;
        }

        if let Some(table_index) = palshift {
            let ps_path = format!("data/global/{category}/{token}/cof/palshift.dat");
            if !self.cache.is_known_missing(&ps_path) {
                if self.gamefiles.contains(&ps_path) {
                    if let Ok(ps) = self.cache.load_palshift(self.gamefiles, &ps_path) {
                        actor.set_default_palshift(ps, table_index);
                    }
                } else {
                    self.cache.mark_missing(&ps_path);
                }
            }
        }
        Some((actor, cof_key))
    }

    fn load_sprite_cached(&mut self, path: &str) -> Option<CachedSprite> {
        let key = path.to_ascii_lowercase();
        if let Some(existing) = self.sprites.get(&key) {
            return existing.clone();
        }
        let result = if self.cache.is_known_missing(&key) {
            None
        } else if !self.gamefiles.contains(&key) {
            self.cache.mark_missing(&key);
            None
        } else if key.ends_with(".dcc") {
            self.cache.load_dcc(self.gamefiles, &key).ok().map(CachedSprite::Dcc)
        } else {
            self.cache.load_dc6(self.gamefiles, &key).ok().map(CachedSprite::Dc6)
        };
        self.sprites.insert(key, result.clone());
        result
    }

    fn try_object_single_layer(
        &mut self,
        token: &str,
        md: &str,
        additive: bool,
    ) -> Option<LegacyActorSprite> {
        let blend = if additive {
            LegacyBlendMode::Additive
        } else {
            LegacyBlendMode::Opaque
        };
        for comp in ["tr", "s1", "s2", "s3", "s4", "s5"] {
            let dcc_path = format!("data/global/objects/{token}/{comp}/{token}{comp}lit{md}hth.dcc");
            if let Some(CachedSprite::Dcc(dcc)) = self.load_sprite_cached(&dcc_path) {
                return Some(LegacyActorSprite::Dcc {
                    sprite: dcc,
                    direction: 0,
                    frame: 0,
                    palshift: None,
                    blend,
                });
            }
            let dc6_path = format!("data/global/objects/{token}/{comp}/{token}{comp}lit{md}hth.dc6");
            if let Some(CachedSprite::Dc6(dc6)) = self.load_sprite_cached(&dc6_path) {
                return Some(LegacyActorSprite::Dc6 {
                    sprite: dc6,
                    direction: 0,
                    frame: 0,
                    palshift: None,
                    blend,
                });
            }
        }
        None
    }

    fn resolve_object_sprite(
        &mut self,
        token: &str,
        mode: u8,
        additive: bool,
    ) -> Option<(LegacyActorSprite, Option<String>)> {
        if token.is_empty() {
            return None;
        }
        let md = object_mode_code(mode);
        if let Some((comp, cof_key)) =
            self.load_composite_cached("objects", token, md, "hth", &[], None, true)
        {
            return Some((
                LegacyActorSprite::Composite {
                    actor: comp,
                    direction: 0,
                    frame: 0,
                },
                Some(cof_key),
            ));
        }
        if let Some(sprite) = self.try_object_single_layer(token, md, additive) {
            return Some((sprite, None));
        }
        for fallback_md in ["nu", "on"] {
            if fallback_md == md {
                continue;
            }
            if let Some((comp, cof_key)) =
                self.load_composite_cached("objects", token, fallback_md, "hth", &[], None, true)
            {
                return Some((
                    LegacyActorSprite::Composite {
                        actor: comp,
                        direction: 0,
                        frame: 0,
                    },
                    Some(cof_key),
                ));
            }
        }
        for fallback_md in ["nu", "on"] {
            if fallback_md == md {
                continue;
            }
            if let Some(sprite) = self.try_object_single_layer(token, fallback_md, additive) {
                return Some((sprite, None));
            }
        }
        None
    }

    fn resolve_overlay_sprite(&mut self, filename: &str) -> Option<CachedSprite> {
        if filename.is_empty() {
            return None;
        }
        let dcc_path = format!("data/global/overlays/{filename}.dcc");
        if let Some(s) = self.load_sprite_cached(&dcc_path) {
            return Some(s);
        }
        let dc6_path = format!("data/global/overlays/{filename}.dc6");
        self.load_sprite_cached(&dc6_path)
    }

    fn resolve_missile_sprite(&mut self, cel_file: &str) -> Option<CachedSprite> {
        if cel_file.is_empty() {
            return None;
        }
        let dcc_path = format!("data/global/missiles/{cel_file}.dcc");
        if let Some(s) = self.load_sprite_cached(&dcc_path) {
            return Some(s);
        }
        let dc6_path = format!("data/global/missiles/{cel_file}.dc6");
        self.load_sprite_cached(&dc6_path)
    }

    fn resolve_ground_item_sprite(
        &mut self,
        item: &LegacyGroundItemInput,
    ) -> (Option<Arc<Dc6>>, Option<u8>) {
        let quality_def = match (item.quality, item.quality_row) {
            (Some(5), Some(row)) => self.tables.set_items.get(&row).cloned(),
            (Some(7), Some(row)) => self.tables.unique_items.get(&row).cloned(),
            _ => None,
        };
        let color_idx = item.transform_color.or_else(|| {
            quality_def
                .as_ref()
                .and_then(|d| d.inv_transform.or(d.chr_transform))
        });

        if let Some(flip) = quality_def.as_ref().and_then(|d| d.flippyfile.as_deref()) {
            let path = format!("data/global/items/{flip}.dc6");
            if let Some(CachedSprite::Dc6(dc6)) = self.load_sprite_cached(&path) {
                return (Some(dc6), color_idx);
            }
        }

        let code_lc = item.code.to_ascii_lowercase();
        let flip = self
            .tables
            .item_flippies
            .get(&code_lc)
            .cloned()
            .unwrap_or_else(|| {
                if item.is_gold {
                    "flpgld".into()
                } else {
                    "flpbox".into()
                }
            });
        let path = format!("data/global/items/{flip}.dc6");
        if let Some(CachedSprite::Dc6(dc6)) = self.load_sprite_cached(&path) {
            return (Some(dc6), color_idx);
        }
        let fallback = if item.is_gold {
            "data/global/items/flpgld.dc6"
        } else {
            "data/global/items/flpbox.dc6"
        };
        let dc6 = match self.load_sprite_cached(fallback) {
            Some(CachedSprite::Dc6(dc6)) => Some(dc6),
            _ => None,
        };
        (dc6, color_idx)
    }

    /// Renders one complete classic 2D frame on CPU and presents it onto `swap` via [`LegacyBlitPass`].
    pub fn render_and_present(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        swap: &wgpu::Texture,
        input: &LegacyFrameInput,
    ) -> Result<LegacyFrameOutput, String> {
        self.sync_active_plan();
        let now_s = f64::from(input.time_s);
        if now_s.is_finite() && now_s > self.last_env_time_s {
            let dt = now_s - self.last_env_time_s;
            self.last_env_time_s = now_s;
            advance_env_clock(&mut self.env_clock, &mut self.env_objects, dt);
        }
        let pl2 = self.ensure_act_palette(input.act)?;

        let swap_size = (swap.width(), swap.height());
        let aspect = self.presentation.aspect;
        let src_size = self
            .presentation
            .renderer
            .set_effective_resolution(swap_size, aspect);
        let viewport = LegacyViewport::new(
            src_size,
            swap_size,
            aspect,
            (input.camera_subtile[0], input.camera_subtile[1]),
        );
        let ui_viewport = LegacyUiViewport::from_viewport(&viewport);
        self.last_viewport = Some(viewport);
        self.last_ui_viewport = Some(ui_viewport);

        let (ambient_light, ambient_tint) = input
            .level_id
            .and_then(|id| self.tables.levels.get(&id))
            .map_or((22, [1.0, 1.0, 1.0]), |info| {
                (info.ambient_light, info.ambient_tint)
            });

        let mut actors: Vec<LegacyActor> = Vec::with_capacity(
            1 + input.monsters.len()
                + input.objects.len()
                + input.ground_items.len()
                + input.other_players.len(),
        );
        let mut overlays: Vec<LegacyOverlay> = Vec::with_capacity(input.overlays.len());
        let mut missiles: Vec<LegacyMissile> = Vec::with_capacity(input.missiles.len() + 8);
        let mut lights: Vec<LegacyLight> = Vec::with_capacity(
            self.preset_lights.len() + self.preset_ambient_objects.len() + input.overlays.len() + 8,
        );
        lights.extend_from_slice(&self.preset_lights);

        let mut unit_bounds = Vec::with_capacity(input.monsters.len());
        let mut unit_name_anchors = Vec::with_capacity(input.monsters.len());
        let mut object_bounds = Vec::with_capacity(input.objects.len());
        let mut object_roots = Vec::with_capacity(input.objects.len());
        let mut stash_root = None;
        let mut item_bounds = Vec::with_capacity(input.ground_items.len());
        let mut player_bounds = Vec::with_capacity(input.other_players.len());

        let mut hero_pos = None;
        if let Some(hero) = &input.hero {
            hero_pos = Some((hero.subtile[0], hero.subtile[1]));
            lights.push(LegacyLight {
                world_x: hero.subtile[0],
                world_y: hero.subtile[1],
                radius_subtiles: 15.0,
                intensity: 0.85,
                tint_rgb: [1.03, 1.02, 1.00],
            });
            let tok = hero_class_token(hero.class);
            let (def_wc, def_eq) = hero_default_weapon(hero.class);
            let use_defaults = hero.weapon_class.is_empty() && hero.equipment.is_empty();
            let wc = if hero.weapon_class.is_empty() {
                def_wc
            } else {
                hero.weapon_class.as_str()
            };
            let equip_owned: Vec<(Component, String)>;
            let equip: &[(Component, String)] = if use_defaults {
                equip_owned = def_eq.iter().map(|&(c, s)| (c, s.to_owned())).collect();
                &equip_owned
            } else {
                &hero.equipment
            };
            if let Some((mut comp, cof_key)) =
                self.load_composite_cached("chars", tok, hero.mode.code(), wc, equip, None, false)
            {
                if !hero.component_colors.is_empty() {
                    self.apply_component_colors(&mut comp, input.act, &pl2, &hero.component_colors);
                }
                let dir = classic_dir_to_dcc(hero.dir64, comp.cof.directions);
                let (fps, fpd) = self.resolve_anim_timing(&cof_key, &comp.cof);
                let frame = advance_hero_frame(hero.mode, hero.anim_time_s, fps, fpd);
                let mut actor = LegacyActor::new(
                    hero.subtile[0],
                    hero.subtile[1],
                    LegacyActorSprite::Composite {
                        actor: comp,
                        direction: dir,
                        frame,
                    },
                );
                actor.cast_shadow = !matches!(hero.mode, LegacyHeroMode::Dead);
                actors.push(actor);
            }
        }

        for peer in &input.other_players {
            let tok = hero_class_token(peer.class);
            let (def_wc, def_eq) = hero_default_weapon(peer.class);
            let use_defaults = peer.weapon_class.is_empty() && peer.equipment.is_empty();
            let wc = if peer.weapon_class.is_empty() {
                def_wc
            } else {
                peer.weapon_class.as_str()
            };
            let equip_owned: Vec<(Component, String)>;
            let equip: &[(Component, String)] = if use_defaults {
                equip_owned = def_eq.iter().map(|&(c, s)| (c, s.to_owned())).collect();
                &equip_owned
            } else {
                &peer.equipment
            };
            if let Some((mut comp, cof_key)) =
                self.load_composite_cached("chars", tok, peer.mode.code(), wc, equip, None, false)
            {
                if !peer.component_colors.is_empty() {
                    self.apply_component_colors(&mut comp, input.act, &pl2, &peer.component_colors);
                }
                let dir = classic_dir_to_dcc(peer.dir64, comp.cof.directions);
                let (fps, fpd) = self.resolve_anim_timing(&cof_key, &comp.cof);
                let frame = advance_hero_frame(peer.mode, peer.anim_time_s, fps, fpd);
                let sprite = LegacyActorSprite::Composite {
                    actor: comp,
                    direction: dir,
                    frame,
                };
                if let Some(rel) = sprite.sprite_bounds() {
                    player_bounds.push((
                        peer.player_id,
                        viewport.world_box_to_screen(peer.subtile[0], peer.subtile[1], rel),
                    ));
                }
                let mut actor = LegacyActor::new(peer.subtile[0], peer.subtile[1], sprite);
                actor.cast_shadow = !matches!(peer.mode, LegacyHeroMode::Dead);
                actors.push(actor);
            }
        }

        for mob in &input.monsters {
            let Some(def) = self.tables.monsters.get(&mob.class_id).cloned() else {
                continue;
            };
            let md = monmode_code(mob.mode);
            let palshift = effective_monster_palshift(mob.palshift, def.trans_lvl);
            if let Some((comp, cof_key)) = self.load_composite_cached(
                "monsters",
                &def.code,
                md,
                &def.base_w,
                &def.equipment,
                palshift,
                false,
            ) {
                let dir = classic_dir_to_dcc(mob.dir64, comp.cof.directions);
                let (fps, fpd) = self.resolve_anim_timing(&cof_key, &comp.cof);
                let frame = if mob.mode == 12 {
                    fpd.saturating_sub(1)
                } else if mob.mode == 0 {
                    ((mob.anim_time_s.max(0.0) * fps) as usize).min(fpd - 1)
                } else {
                    ((mob.anim_time_s.max(0.0) * fps) as usize) % fpd
                };
                let sprite = LegacyActorSprite::Composite {
                    actor: comp,
                    direction: dir,
                    frame,
                };
                let rel = sprite.sprite_bounds().unwrap_or([-18, -56, 18, 4]);
                let rect = viewport.world_box_to_screen(mob.subtile[0], mob.subtile[1], rel);
                unit_bounds.push((mob.supplier_key, rect));
                unit_name_anchors.push((mob.supplier_key, [rect[0] + rect[2] * 0.5, rect[1]]));
                let mut actor = LegacyActor::new(mob.subtile[0], mob.subtile[1], sprite);
                actor.cast_shadow = mob.mode != 12;
                actor.selected = mob.selected;
                actors.push(actor);
            }
        }

        for obj in &input.objects {
            let Some(def) = self.tables.objects.get(&obj.objects_record).cloned() else {
                continue;
            };
            let mode = resolve_ambient_object_mode(
                env_effect_class(None, &def.token),
                obj.mode,
                &self.env_objects,
            );
            let light_d = def.light_diameter_for_mode(mode);
            if light_d > 0.0 {
                lights.push(LegacyLight {
                    world_x: obj.subtile[0],
                    world_y: obj.subtile[1],
                    radius_subtiles: (light_d * 0.9).clamp(6.0, 24.0),
                    intensity: 0.95,
                    tint_rgb: def.light_rgb,
                });
            }
            let (root_x, root_y) = viewport.world_to_screen(obj.subtile[0], obj.subtile[1]);
            object_roots.push((obj.supplier_key, [root_x, root_y]));
            if obj.objects_record == 267 {
                stash_root = Some((obj.supplier_key, [root_x, root_y]));
            }
            let mode_def = def.mode_def(mode);
            let draw_under = def.draw_under_for_mode(mode);
            let (wx, wy) = apply_pixel_offset(obj.subtile, def.x_offset, def.y_offset);

            if let Some((mut sprite, cof_key)) =
                self.resolve_object_sprite(&def.token, mode, def.additive)
            {
                match &mut sprite {
                    LegacyActorSprite::Composite { actor, frame, .. } => {
                        let (fallback_fps, fpd) = cof_key
                            .as_deref()
                            .map_or_else(|| (actor.cof.fps(), actor.cof.frames_per_direction.max(1)), |k| {
                                self.resolve_anim_timing(k, &actor.cof)
                            });
                        *frame = advance_object_frame(mode_def, obj.anim_time_s, fallback_fps, fpd);
                    }
                    LegacyActorSprite::Dcc {
                        sprite: dcc, frame, ..
                    } => {
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        *frame = advance_object_frame(mode_def, obj.anim_time_s, 16.0, fpd);
                    }
                    LegacyActorSprite::Dc6 {
                        sprite: dc6, frame, ..
                    } => {
                        let fpd = (dc6.frames_per_direction as usize).max(1);
                        *frame = advance_object_frame(mode_def, obj.anim_time_s, 16.0, fpd);
                    }
                }
                let rel = sprite.sprite_bounds().unwrap_or([-24, -48, 24, 12]);
                object_bounds.push((
                    obj.supplier_key,
                    viewport.world_box_to_screen(wx, wy, rel),
                ));
                if def.additive {
                    match sprite {
                        LegacyActorSprite::Dcc {
                            sprite: dcc,
                            direction,
                            frame,
                            ..
                        } => {
                            missiles.push(LegacyMissile {
                                world_x: wx,
                                world_y: wy,
                                z_px: 0,
                                sprite: LegacyMissileSprite::Dcc {
                                    sprite: dcc,
                                    direction,
                                    frame,
                                },
                                blend: LegacyBlendMode::Additive,
                                full_bright: true,
                            });
                            continue;
                        }
                        LegacyActorSprite::Dc6 {
                            sprite: dc6,
                            direction,
                            frame,
                            ..
                        } => {
                            missiles.push(LegacyMissile {
                                world_x: wx,
                                world_y: wy,
                                z_px: 0,
                                sprite: LegacyMissileSprite::Dc6 {
                                    sprite: dc6,
                                    direction,
                                    frame,
                                },
                                blend: LegacyBlendMode::Additive,
                                full_bright: true,
                            });
                            continue;
                        }
                        LegacyActorSprite::Composite { .. } => {}
                    }
                }
                let mut actor = LegacyActor::new(wx, wy, sprite);
                actor.cast_shadow = !def.additive && !draw_under;
                actor.selected = obj.selected;
                actor.draw_under = draw_under;
                actors.push(actor);
            } else {
                object_bounds.push((
                    obj.supplier_key,
                    viewport.world_box_to_screen(obj.subtile[0], obj.subtile[1], [-24, -36, 24, 12]),
                ));
            }
        }

        let preset_ambients = self.preset_ambient_objects.clone();
        for amb in &preset_ambients {
            let duplicated = input.objects.iter().any(|o| {
                (o.subtile[0] - amb.subtile[0]).abs() <= 2.5
                    && (o.subtile[1] - amb.subtile[1]).abs() <= 2.5
                    && o.objects_record == amb.objects_record
            });
            if duplicated {
                continue;
            }
            let mode =
                resolve_ambient_object_mode(amb.env_class, amb.base_mode, &self.env_objects);
            let (mode_def, draw_under) =
                if let Some(def) = self.tables.objects.get(&amb.objects_record) {
                    let light_d = def.light_diameter_for_mode(mode);
                    if light_d > 0.0 {
                        lights.push(LegacyLight {
                            world_x: amb.subtile[0],
                            world_y: amb.subtile[1],
                            radius_subtiles: (light_d * 0.9).clamp(6.0, 24.0),
                            intensity: 0.95,
                            tint_rgb: def.light_rgb,
                        });
                    }
                    (def.mode_def(mode), def.draw_under_for_mode(mode))
                } else {
                    (ClassicObjectMode::default(), false)
                };
            let (wx, wy) = apply_pixel_offset(amb.subtile, amb.x_offset, amb.y_offset);
            if let Some((mut sprite, cof_key)) =
                self.resolve_object_sprite(&amb.token, mode, amb.additive)
            {
                match &mut sprite {
                    LegacyActorSprite::Dcc {
                        sprite: dcc, frame, ..
                    } => {
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        *frame = advance_object_frame(mode_def, input.time_s, 16.0, fpd);
                        if amb.additive {
                            missiles.push(LegacyMissile {
                                world_x: wx,
                                world_y: wy,
                                z_px: 0,
                                sprite: LegacyMissileSprite::Dcc {
                                    sprite: Arc::clone(dcc),
                                    direction: 0,
                                    frame: *frame,
                                },
                                blend: LegacyBlendMode::Additive,
                                full_bright: true,
                            });
                            continue;
                        }
                    }
                    LegacyActorSprite::Dc6 {
                        sprite: dc6, frame, ..
                    } => {
                        let fpd = (dc6.frames_per_direction as usize).max(1);
                        *frame = advance_object_frame(mode_def, input.time_s, 16.0, fpd);
                        if amb.additive {
                            missiles.push(LegacyMissile {
                                world_x: wx,
                                world_y: wy,
                                z_px: 0,
                                sprite: LegacyMissileSprite::Dc6 {
                                    sprite: Arc::clone(dc6),
                                    direction: 0,
                                    frame: *frame,
                                },
                                blend: LegacyBlendMode::Additive,
                                full_bright: true,
                            });
                            continue;
                        }
                    }
                    LegacyActorSprite::Composite { actor, frame, .. } => {
                        let (fallback_fps, fpd) = cof_key
                            .as_deref()
                            .map_or_else(|| (actor.cof.fps(), actor.cof.frames_per_direction.max(1)), |k| {
                                self.resolve_anim_timing(k, &actor.cof)
                            });
                        *frame = advance_object_frame(mode_def, input.time_s, fallback_fps, fpd);
                    }
                }
                let mut actor = LegacyActor::new(wx, wy, sprite);
                actor.cast_shadow = false;
                actor.draw_under = draw_under;
                actors.push(actor);
            }
        }

        for item in &input.ground_items {
            let (dc6_opt, color_idx) = self.resolve_ground_item_sprite(item);
            if let Some(dc6) = dc6_opt {
                let frame = (dc6.frames_per_direction as usize).saturating_sub(1);
                let sprite = LegacyActorSprite::Dc6 {
                    sprite: dc6,
                    direction: 0,
                    frame,
                    palshift: None,
                    blend: LegacyBlendMode::Opaque,
                };
                let rel = sprite.sprite_bounds().unwrap_or([-12, -16, 12, 4]);
                item_bounds.push((
                    item.supplier_key,
                    viewport.world_box_to_screen(item.subtile[0], item.subtile[1], rel),
                ));
                let mut actor = LegacyActor::new(item.subtile[0], item.subtile[1], sprite);
                actor.cast_shadow = false;
                actor.color_map = color_idx.and_then(|idx| self.resolve_item_color_map(&pl2, idx));
                actors.push(actor);
            } else {
                item_bounds.push((
                    item.supplier_key,
                    viewport.world_box_to_screen(item.subtile[0], item.subtile[1], [-12, -16, 12, 4]),
                ));
            }
        }

        for ov in &input.overlays {
            let Some(def) = self.tables.overlays.get(&ov.overlay_id).cloned() else {
                continue;
            };
            let Some(cached) = self.resolve_overlay_sprite(&def.filename) else {
                continue;
            };
            let raw_frame = (ov.elapsed_secs.max(0.0) * def.fps) as usize;
            let sprite = match cached {
                CachedSprite::Dcc(dcc) => {
                    let fpd = (dcc.frames_per_direction as usize).max(1);
                    if !ov.looping && raw_frame >= fpd {
                        continue;
                    }
                    let dir = if def.num_directions > 1 && dcc.direction_count() > 1 {
                        classic_dir_to_dcc(ov.dir64, dcc.direction_count())
                    } else {
                        0
                    };
                    LegacyOverlaySprite::Dcc {
                        sprite: dcc,
                        direction: dir,
                        frame: raw_frame % fpd,
                    }
                }
                CachedSprite::Dc6(dc6) => {
                    let fpd = (dc6.frames_per_direction as usize).max(1);
                    if !ov.looping && raw_frame >= fpd {
                        continue;
                    }
                    let dir = if def.num_directions > 1 && dc6.directions > 1 {
                        classic_dir_to_dcc(ov.dir64, dc6.directions as usize)
                    } else {
                        0
                    };
                    LegacyOverlaySprite::Dc6 {
                        sprite: dc6,
                        direction: dir,
                        frame: raw_frame % fpd,
                    }
                }
            };
            if def.init_radius > 0.0 {
                lights.push(LegacyLight {
                    world_x: ov.world_x,
                    world_y: ov.world_y,
                    radius_subtiles: (def.init_radius * 0.85).clamp(4.0, 20.0),
                    intensity: 0.85,
                    tint_rgb: def.light_rgb,
                });
            }
            let full_bright = matches!(
                def.blend,
                LegacyBlendMode::Additive | LegacyBlendMode::MaxComponent
            ) || def.init_radius > 0.0;
            overlays.push(LegacyOverlay {
                world_x: ov.world_x,
                world_y: ov.world_y,
                sprite,
                pre_draw: def.pre_draw,
                x_offset: def.x_offset,
                y_offset: def.y_offset,
                blend: def.blend,
                full_bright,
                color_map: None,
            });
        }

        for mis in &input.missiles {
            let Some(def) = self.tables.missiles.get(&mis.missile_id).cloned() else {
                continue;
            };
            if def.light_diameter > 0.0 {
                lights.push(LegacyLight {
                    world_x: mis.subtile[0],
                    world_y: mis.subtile[1],
                    radius_subtiles: (def.light_diameter * 0.85).clamp(4.0, 18.0),
                    intensity: 0.9,
                    tint_rgb: def.light_rgb,
                });
            }
            if let Some(cached) = self.resolve_missile_sprite(&def.cel_file) {
                let sprite = match cached {
                    CachedSprite::Dcc(dcc) => {
                        let dir = classic_dir_to_dcc(mis.dir64, dcc.direction_count());
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        let frame = ((mis.anim_time_s.max(0.0) * 20.0) as usize) % fpd;
                        LegacyMissileSprite::Dcc {
                            sprite: dcc,
                            direction: dir,
                            frame,
                        }
                    }
                    CachedSprite::Dc6(dc6) => {
                        let dir = classic_dir_to_dcc(mis.dir64, dc6.directions as usize);
                        let fpd = (dc6.frames_per_direction as usize).max(1);
                        let frame = ((mis.anim_time_s.max(0.0) * 20.0) as usize) % fpd;
                        LegacyMissileSprite::Dc6 {
                            sprite: dc6,
                            direction: dir,
                            frame,
                        }
                    }
                };
                missiles.push(LegacyMissile {
                    world_x: mis.subtile[0],
                    world_y: mis.subtile[1],
                    z_px: mis.z_px,
                    sprite,
                    blend: def.blend,
                    full_bright: def.full_bright,
                });
            }
        }

        let frame = self.presentation.renderer.render_with_tile_map_ext(
            &self.tile_map,
            &actors,
            &overlays,
            &missiles,
            &lights,
            ambient_light,
            ambient_tint,
            hero_pos,
            3,
            &pl2,
            input.camera_subtile[0],
            input.camera_subtile[1],
        );

        let swap_format = swap.format();
        if self.blit.as_ref().is_none_or(|(fmt, _)| *fmt != swap_format) {
            let pass =
                LegacyBlitPass::new_with_size(device, swap_format, (frame.width, frame.height));
            self.blit = Some((swap_format, pass));
        }
        let (_, blit) = self.blit.as_mut().expect("blit initialized");
        blit.upload_frame(device, queue, frame.width, frame.height, &frame.rgba);

        let view = swap.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d2r-legacy-present-encoder"),
        });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d2r-legacy-present-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            blit.draw(
                queue,
                &mut rpass,
                swap_size,
                self.presentation.emulation,
                aspect,
            );
        }
        queue.submit(Some(encoder.finish()));

        Ok(LegacyFrameOutput {
            viewport,
            ui_viewport,
            unit_bounds,
            unit_name_anchors,
            object_bounds,
            object_roots,
            stash_root,
            item_bounds,
            player_bounds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use crate::world_frame::unit_overlay::{StagedOverlayOwner, StagedOverlays};
    use d2r_legacy::animdata::{AnimData, ANIMDATA_BUCKETS, ANIMDATA_RECORD_BYTES};
    use d2r_legacy::cof::{classic_dir_to_dcc, delta_to_dir64};
    use d2r_legacy::dt1::Dt1;
    use d2r_legacy::palette::{Palette, Pl2};
    use d2r_legacy::renderer::LegacyResolution;
    use tables::{
        overlay_blend_from_trans, parse_base_items_table, parse_colors_table,
        parse_itemtypes_table, parse_levels_table, parse_monstats2_table, parse_monstats_table,
        parse_objects_table, parse_overlay_table, parse_quality_items_table,
    };

    #[test]
    fn hero_tokens_and_monmode_codes_cover_all_classes() {
        assert_eq!(hero_class_token(0), "am");
        assert_eq!(hero_class_token(1), "so");
        assert_eq!(hero_class_token(2), "ne");
        assert_eq!(hero_class_token(3), "pa");
        assert_eq!(hero_class_token(4), "ba");
        assert_eq!(hero_class_token(5), "dz");
        assert_eq!(hero_class_token(6), "ai");
        assert_eq!(hero_class_token(7), "ne");

        assert_eq!(monmode_code(0), "dt");
        assert_eq!(monmode_code(1), "nu");
        assert_eq!(monmode_code(2), "wl");
        assert_eq!(monmode_code(4), "a1");
        assert_eq!(monmode_code(12), "dd");
        assert_eq!(monmode_code(15), "rn");

        assert_eq!(object_mode_code(0), "nu");
        assert_eq!(object_mode_code(1), "op");
        assert_eq!(object_mode_code(2), "on");
        assert_eq!(object_mode_code(3), "s1");
        assert_eq!(object_mode_code(4), "s2");
        assert_eq!(object_mode_code(5), "s3");
        assert_eq!(object_mode_code(6), "s4");
        assert_eq!(object_mode_code(7), "s5");
        assert_eq!(object_mode_code(99), "nu");
    }

    #[test]
    fn viewport_roundtrip_and_direction_mapping_in_render_host() {
        for src in [(640, 480), (800, 600)] {
            for aspect in [LegacyAspectMode::Pillarbox4x3, LegacyAspectMode::WidescreenFit] {
                let vp = LegacyViewport::new(src, (1920, 1080), aspect, (157.0, 82.0));
                let (sx, sy) = vp.world_to_screen(160.5, 79.5);
                let (wx, wy) = vp.screen_to_world(sx, sy).expect("in viewport");
                assert!((wx - 160.5).abs() < 1e-3 && (wy - 79.5).abs() < 1e-3);
            }
        }
        assert_eq!(classic_dir_to_dcc(delta_to_dir64(1.0, 1.0), 8), 4);
        assert_eq!(classic_dir_to_dcc(delta_to_dir64(0.0, -1.0), 8), 2);
    }

    #[test]
    fn tile_map_culling_bounds_stay_compact() {
        let (min_tx, max_tx, min_ty, max_ty) =
            LegacyTileMap::visible_tile_bounds(157.0, 82.0, 800, 600, 3);
        assert!(max_tx - min_tx < 40);
        assert!(max_ty - min_ty < 40);
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
        let map = LegacyTileMap::new();
        let frame = renderer.render_with_tile_map(&map, &[], &[], &[], 20, None, 3, &pl2, 157.0, 82.0);
        assert_eq!((frame.width, frame.height), (800, 600));
        let _ = std::mem::size_of::<Dt1>();
    }

    #[test]
    fn overlay_table_parses_columns_blends_and_row_indices() {
        let tsv = "\
overlay\tFilename\tTrans\tXoffset\tYoffset\tPreDraw\tInitRadius\tRadius\tAnimRate\tRed\tGreen\tBlue\tNumDirections
poison\tpoison01\t2\t0\t-12\t0\t0\t0\t16\t0\t255\t0\t1

lightning\tcommon\\Light01.DCC\t3\t4\t-8\t1\t1\t10\t8\t120\t180\t255\t8
energy_shield\tESOrb\t5\t-3\t5\t1\t0\t0\t0\t0\t0\t0\t1
Expansion\t\t\t\t\t\t\t\t\t\t\t\t
aura_might\tPalAuraMight\t6\t0\t0\t1\t6\t4\t20\t255\t200\t100\t1
";
        let map = parse_overlay_table(tsv);
        assert_eq!(map.len(), 4);

        let p = &map[&0];
        assert_eq!(p.key, "poison");
        assert_eq!(p.filename, "poison01");
        assert_eq!(p.blend, LegacyBlendMode::Alpha75);
        assert_eq!((p.x_offset, p.y_offset), (0, -12));
        assert!(!p.pre_draw);
        assert_eq!(p.init_radius, 0.0);
        assert!((p.fps - 25.0).abs() < 1e-4);

        let l = &map[&1];
        assert_eq!(l.filename, "common/light01");
        assert_eq!(l.blend, LegacyBlendMode::Additive);
        assert_eq!((l.x_offset, l.y_offset), (4, -8));
        assert!(l.pre_draw);
        assert_eq!(l.init_radius, 10.0);
        assert!((l.fps - 12.5).abs() < 1e-4);
        assert_eq!(l.num_directions, 8);
        assert!(l.light_rgb[2] > l.light_rgb[0]);

        let es = &map[&2];
        assert_eq!(es.blend, LegacyBlendMode::Opaque);
        assert!((es.fps - 16.0).abs() < 1e-4);
        assert_eq!(es.light_rgb, [1.0, 1.0, 1.0]);

        let m = &map[&3];
        assert_eq!(m.key, "aura_might");
        assert_eq!(m.blend, LegacyBlendMode::Alpha75);
        assert_eq!(m.init_radius, 6.0);
        assert!((m.fps - 31.25).abs() < 1e-4);

        assert_eq!(overlay_blend_from_trans(0), LegacyBlendMode::Alpha25);
        assert_eq!(overlay_blend_from_trans(1), LegacyBlendMode::Alpha50);
        assert_eq!(overlay_blend_from_trans(2), LegacyBlendMode::Alpha75);
        assert_eq!(overlay_blend_from_trans(3), LegacyBlendMode::Additive);
        assert_eq!(overlay_blend_from_trans(4), LegacyBlendMode::Additive);
        assert_eq!(overlay_blend_from_trans(5), LegacyBlendMode::Opaque);
        assert_eq!(overlay_blend_from_trans(6), LegacyBlendMode::Alpha75);
        assert_eq!(overlay_blend_from_trans(8), LegacyBlendMode::Opaque);
    }

    #[test]
    fn monstats_trans_lvl_applies_only_when_rank_palshift_absent() {
        let ms2 = parse_monstats2_table("Id\tBaseW\tRHv\nfallen1\t1hs\tclb,axe\n");
        let ms = parse_monstats_table(
            "Id\t*hcIdx\tCode\tMonStatsEx\tTransLvl\n\
             fallen1\t19\tFA\tfallen1\t0\n\
             carver1\t20\tFA\tfallen1\t3\n",
            &ms2,
        );
        let fallen = &ms[&19];
        assert_eq!(fallen.code, "fa");
        assert_eq!(fallen.base_w, "1hs");
        assert_eq!(fallen.trans_lvl, 0);
        assert_eq!(effective_monster_palshift(None, fallen.trans_lvl), None);
        assert_eq!(effective_monster_palshift(Some(4), fallen.trans_lvl), Some(4));

        let carver = &ms[&20];
        assert_eq!(carver.trans_lvl, 3);
        assert_eq!(effective_monster_palshift(None, carver.trans_lvl), Some(3));
        assert_eq!(effective_monster_palshift(Some(2), carver.trans_lvl), Some(2));
    }

    #[test]
    fn unique_set_flippy_and_colors_transform_resolve_cleanly() {
        let colors = parse_colors_table("Transform Color\tCode\nWhite\twhit\nLight Grey\tlgry\nCrystal Red\tcred\nDark Purple\tdpur\n");
        assert_eq!(colors["whit"], 0);
        assert_eq!(colors["lgry"], 1);
        assert_eq!(colors["cred"], 2);
        assert_eq!(colors["dpur"], 3);

        let uniques = parse_quality_items_table(
            "index\t*ID\tflippyfile\tinvtransform\tchrtransform\n\
             The Gnasher\t0\tflphax\tcred\tcred\n\
             Expansion\t\t\t\t\n\
             Harlequin Crest\t250\tflpcap\t\tdpur\n",
            &colors,
        );
        assert_eq!(uniques[&0].flippyfile.as_deref(), Some("flphax"));
        assert_eq!(uniques[&0].inv_transform, Some(2));
        assert_eq!(uniques[&250].flippyfile.as_deref(), Some("flpcap"));
        assert_eq!(uniques[&250].inv_transform, None);
        assert_eq!(uniques[&250].chr_transform, Some(3));

        let sets = parse_quality_items_table(
            "index\t*ID\tflippyfile\tinvtransform\tchrtransform\n\
             Set Armor\t79\tflpplt\tdpur\tdpur\n\
             White Gem Item\t80\tflprng\t0\t0\n",
            &colors,
        );
        assert_eq!(sets[&79].flippyfile.as_deref(), Some("flpplt"));
        assert_eq!(sets[&79].inv_transform, Some(3));
        assert_eq!(sets[&80].inv_transform, Some(0));
        assert_eq!(sets[&80].chr_transform, Some(0));

        let mut ct = ClassicTables::default();
        ct.colors = colors;
        assert_eq!(ct.color_index("0"), Some(0));
        assert_eq!(ct.color_index("whit"), Some(0));
        assert_eq!(ct.color_index("cred"), Some(2));
        assert_eq!(ct.color_index(""), None);

        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        assert!(pl2.item_transform_map(usize::from(sets[&79].inv_transform.unwrap())).is_some());
    }

    #[test]
    fn objects_table_parses_all_modes_and_dual_schema_lighting() {
        let classic_tsv = "\
Name\tToken\tFrameDelta0\tFrameDelta1\tFrameDelta2\tFrameDelta3\tCycleAnim0\tCycleAnim1\tCycleAnim2\tStart0\tStart1\tOrderFlag0\tOrderFlag1\tLit0\tLit1\tLit2\tRed\tGreen\tBlue\tDrawUnder\tXoffset\tYoffset\tTrans
Campfire\tFL\t128\t256\t0\t192\t1\t0\t1\t0\t2\t0\t1\t18\t12\t0\t255\t160\t60\t0\t-4\t6\t1
Expansion\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t
Barrel\tBR\t0\t256\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t255\t255\t255\t1\t0\t0\t0
GroundPad\tWP\t0\t256\t128\t0\t0\t0\t1\t0\t0\t0\t0\t0\t0\t14\t100\t180\t255\t2\t0\t0\t0
";
        let objs = parse_objects_table(classic_tsv);
        let fire = &objs[&0];
        assert_eq!(fire.token, "fl");
        assert!(fire.additive);
        assert_eq!((fire.x_offset, fire.y_offset), (-4, 6));
        assert_eq!(fire.light_diameter_for_mode(0), 18.0);
        assert_eq!(fire.light_diameter_for_mode(1), 12.0);
        assert_eq!(fire.light_diameter_for_mode(2), 0.0);
        assert!(!fire.draw_under_for_mode(0));
        assert!(fire.draw_under_for_mode(1));
        assert_eq!(advance_object_frame(fire.mode_def(0), 1.0, 16.0, 10), 2);
        assert_eq!(advance_object_frame(fire.mode_def(1), 5.0, 16.0, 8), 7);
        assert_eq!(advance_object_frame(fire.mode_def(2), 5.0, 16.0, 8), 0);

        let barrel = &objs[&1];
        assert!(!barrel.draw_under_for_mode(0));
        assert!(!barrel.draw_under_for_mode(1));
        assert!(barrel.draw_under_for_mode(2));

        let wp = &objs[&2];
        assert!(wp.draw_under_for_mode(0));
        assert!(wp.draw_under_for_mode(1));
        assert!(wp.draw_under_for_mode(2));
        assert_eq!(wp.light_diameter_for_mode(0), 0.0);
        assert_eq!(wp.light_diameter_for_mode(2), 14.0);

        let modern_tsv = "\
Class\tToken\tLightDiameter\tLightR\tLightG\tLightB\tTrans
Torch\tTO\t16\t255\t200\t100\t0
";
        let modern = parse_objects_table(modern_tsv);
        assert!(!modern[&0].draw_under_for_mode(0));
        assert_eq!(modern[&0].light_diameter_for_mode(0), 16.0);
        assert!(modern[&0].light_rgb[0] > modern[&0].light_rgb[2]);
    }

    #[test]
    fn levels_table_computes_ambient_light_and_rgb_tint() {
        let tsv = "\
Id\tLevelName\tLevelType\tAct\tDrlgType\tRain\tIsInside\tIntensity\tRed\tGreen\tBlue
1\tRogue Encampment\t1\t0\t3\t1\t0\t0\t180\t140\t120
2\tBlood Moor\t2\t0\t2\t1\t0\t0\t200\t160\t120
8\tDen of Evil\t3\t0\t1\t0\t1\t24\t180\t120\t90
74\tArcane Sanctuary\t15\t1\t1\t0\t1\t96\t0\t0\t255
131\tThrone of Destruction\t31\t4\t1\t0\t1\t160\t255\t0\t0
";
        let (levels, by_name) = parse_levels_table(tsv);
        assert_eq!(by_name["Den of Evil"], 8);

        let town = &levels[&1];
        assert!(!town.is_indoor);
        assert_eq!(town.ambient_light, 27);
        assert_eq!(town.ambient_tint, [1.0, 1.0, 1.0]);

        let moor = &levels[&2];
        assert!(!moor.is_indoor);
        assert_eq!(moor.ambient_light, 28);
        assert_eq!(moor.ambient_tint, [1.0, 1.0, 1.0]);

        let den = &levels[&8];
        assert!(den.is_indoor);
        assert_eq!(den.ambient_light, 8);
        assert!((den.ambient_tint[0] - 1.0).abs() < 1e-4);
        assert!((den.ambient_tint[1] - (0.75 + 0.25 * (120.0 / 180.0))).abs() < 1e-4);
        assert!((den.ambient_tint[2] - (0.75 + 0.25 * (90.0 / 180.0))).abs() < 1e-4);

        let arcane = &levels[&74];
        assert!(arcane.is_indoor);
        assert_eq!(arcane.ambient_tint, [0.75, 0.75, 1.0]);

        let throne = &levels[&131];
        assert!(throne.is_indoor);
        assert!(throne.ambient_light >= 18 && throne.ambient_light <= 21);
        assert_eq!(throne.ambient_tint, [1.0, 0.75, 0.75]);
    }

    #[test]
    fn overlay_tracker_handles_oneshots_holds_following_and_cutting() {
        let t0 = Instant::now();
        let mut tracker = LegacyOverlayTracker::new();
        tracker.set_now(t0);
        tracker.set_overlay_duration(26, 0.5);

        let hero = StagedOverlayOwner::Local(42);
        tracker.set_owner_pose(hero, [120.5, 84.25], 16);
        let pose = tracker.overlay_pose(hero).expect("registered hero pose");
        assert!(tracker.overlay_ready(26));

        let oneshot = tracker.start_overlay(26, pose).expect("start healing oneshot");
        let hold = tracker
            .start_aura_overlay(3, pose, Some((hero, 100)))
            .expect("start aura hold");
        assert!(tracker.overlay_playing(oneshot));
        assert!(tracker.overlay_playing(hold));

        let moved = {
            tracker.set_owner_pose(hero, [125.0, 90.0], 48);
            tracker.overlay_pose(hero).unwrap()
        };
        tracker.follow_overlay(hold, moved);

        let t1 = t0 + Duration::from_millis(250);
        let active_mid = tracker.collect_inputs(t1);
        assert_eq!(active_mid.len(), 2);
        assert!(!active_mid[0].looping);
        assert_eq!(active_mid[0].overlay_id, 26);
        assert_eq!(active_mid[0].dir64, 16);
        assert!(active_mid[1].looping);
        assert_eq!(active_mid[1].overlay_id, 3);
        assert_eq!((active_mid[1].world_x, active_mid[1].world_y), (125.0, 90.0));
        assert_eq!(active_mid[1].dir64, 48);

        let t2 = t0 + Duration::from_millis(600);
        let active_late = tracker.collect_inputs(t2);
        assert_eq!(active_late.len(), 1);
        assert_eq!(active_late[0].overlay_id, 3);
        assert!(!tracker.overlay_playing(oneshot));
        assert!(tracker.overlay_playing(hold));

        tracker.cut_overlay(hold);
        assert!(!tracker.overlay_playing(hold));
        assert!(tracker.collect_inputs(t2).is_empty());
    }

    #[test]
    fn resolve_classic_worn_equipment_covers_armor_weapons_dual_wield_and_swap() {
        let mut tables = ClassicTables::default();
        tables.item_types = parse_itemtypes_table(
            "Code\tEquiv1\tEquiv2\n\
             weap\t\t\n\
             swor\tweap\t\n\
             axe\tweap\t\n\
             staf\tweap\t\n\
             bow\tweap\t\n\
             h2h\tweap\t\n\
             shld\t\t\n\
             shie\tshld\t\n\
             helm\t\t\n\
             circ\thelm\t\n\
             tors\t\t\n",
        );
        parse_base_items_table(
            "code\ttype\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\tcomponent\tflippyfile\n\
             sst\tstaf\tbst\t0\t1\tstf\tstf\t5\tflpstf\n\
             crs\tswor\tcrs\t0\t0\t1hs\t\t5\tflpcrs\n\
             gsd\tswor\tgsd\t1\t1\t1hs\t2hs\t5\tflpgsd\n\
             sbw\tbow\tsbw\t0\t1\tbow\tbow\t6\tflpsbw\n\
             ktr\th2h\tktr\t0\t0\tht1\t\t5\tflpktr\n",
            true,
            &mut tables.item_flippies,
            &mut tables.items,
        );
        parse_base_items_table(
            "code\ttype\talternategfx\trArm\tlArm\tTorso\tLegs\trSPad\tlSPad\tflippyfile\n\
             ful\ttors\tful\t2\t2\t2\t1\t2\t0\tflpplt\n\
             hlm\thelm\thlm\t0\t0\t0\t0\t0\t0\tflphlm\n\
             ci0\tcirc\tci0\t0\t0\t0\t0\t0\t0\tflpci0\n\
             kit\tshie\tkit\t0\t0\t0\t0\t0\t0\tflpkit\n",
            false,
            &mut tables.item_flippies,
            &mut tables.items,
        );

        let (wc, eq) = tables.resolve_classic_worn_equipment(
            1,
            &[(3, "ful".into()), (1, "hlm".into()), (4, "sst".into())],
        );
        assert_eq!(wc, "stf");
        assert!(eq.contains(&(Component::Tr, "hvy".into())));
        assert!(eq.contains(&(Component::Lg, "med".into())));
        assert!(eq.contains(&(Component::S2, "lit".into())));
        assert!(eq.contains(&(Component::Hd, "hlm".into())));
        assert!(eq.contains(&(Component::Rh, "bst".into())));

        let (wc_circ, eq_circ) =
            tables.resolve_classic_worn_equipment(0, &[(1, "ci0".into()), (4, "sbw".into())]);
        assert_eq!(wc_circ, "bow");
        assert!(!eq_circ.iter().any(|(c, _)| *c == Component::Hd));
        assert!(eq_circ.contains(&(Component::Lh, "sbw".into())));

        let (wc_barb_dual, eq_barb_dual) =
            tables.resolve_classic_worn_equipment(4, &[(4, "crs".into()), (5, "crs".into())]);
        assert_eq!(wc_barb_dual, "1ss");
        assert!(eq_barb_dual.contains(&(Component::Rh, "crs".into())));
        assert!(eq_barb_dual.contains(&(Component::Lh, "crs".into())));

        let (wc_barb_2h, _) = tables.resolve_classic_worn_equipment(4, &[(4, "gsd".into())]);
        assert_eq!(wc_barb_2h, "2hs");
        let (wc_barb_1h_sh, eq_barb_sh) =
            tables.resolve_classic_worn_equipment(4, &[(4, "gsd".into()), (5, "kit".into())]);
        assert_eq!(wc_barb_1h_sh, "1hs");
        assert!(eq_barb_sh.contains(&(Component::Sh, "kit".into())));

        let (wc_sin, _) =
            tables.resolve_classic_worn_equipment(6, &[(4, "ktr".into()), (5, "ktr".into())]);
        assert_eq!(wc_sin, "ht2");

        let (wc_swap, eq_swap) =
            tables.resolve_classic_worn_equipment(3, &[(11, "crs".into()), (12, "kit".into())]);
        assert_eq!(wc_swap, "1hs");
        assert!(eq_swap.contains(&(Component::Rh, "crs".into())));
        assert!(eq_swap.contains(&(Component::Sh, "kit".into())));

        let (wc_empty, eq_empty) = tables.resolve_classic_worn_equipment(1, &[]);
        assert_eq!(wc_empty, "hth");
        assert!(eq_empty.is_empty());
    }

    static LEGACY_ASPECT_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct UnsetLegacyAspectEnv {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev: Option<std::ffi::OsString>,
    }

    impl UnsetLegacyAspectEnv {
        fn new() -> Self {
            let lock = LEGACY_ASPECT_ENV_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let prev = std::env::var_os("D2R_LEGACY_ASPECT");
            // SAFETY: serialized via LEGACY_ASPECT_ENV_LOCK; no other test in this crate reads D2R_LEGACY_ASPECT.
            unsafe {
                std::env::remove_var("D2R_LEGACY_ASPECT");
            }
            Self { _lock: lock, prev }
        }
    }

    impl Drop for UnsetLegacyAspectEnv {
        fn drop(&mut self) {
            if let Some(v) = &self.prev {
                unsafe {
                    std::env::set_var("D2R_LEGACY_ASPECT", v);
                }
            }
        }
    }

    #[test]
    fn presentation_options_resolve_and_switch_aspect_mode() {
        let _env = UnsetLegacyAspectEnv::new();

        let default_opts = LegacyVideoOptions::default();
        assert!(default_opts.widescreen);
        let mut state = LegacyPresentationState::from_options(&default_opts);
        assert_eq!(state.aspect, LegacyAspectMode::WidescreenFit);
        let wide_vp = state.viewport_for((1920, 1080), [0.0, 0.0]);
        assert_eq!(wide_vp.src_size, (1066, 600));
        assert_eq!(wide_vp.aspect, LegacyAspectMode::WidescreenFit);

        let mut pillar_opts = LegacyVideoOptions::default();
        pillar_opts.widescreen = false;
        let pillar_state = LegacyPresentationState::from_options(&pillar_opts);
        assert_eq!(pillar_state.aspect, LegacyAspectMode::Pillarbox4x3);
        let pillar_vp = pillar_state.viewport_for((1920, 1080), [0.0, 0.0]);
        assert_eq!(pillar_vp.src_size, (800, 600));
        assert_eq!(pillar_vp.aspect, LegacyAspectMode::Pillarbox4x3);

        state.apply_options(&pillar_opts);
        assert_eq!(state.aspect, LegacyAspectMode::Pillarbox4x3);
        state.apply_options(&default_opts);
        assert_eq!(state.aspect, LegacyAspectMode::WidescreenFit);

        state.set_aspect(LegacyAspectMode::Pillarbox4x3);
        state.apply_options(&default_opts);
        assert_eq!(state.aspect, LegacyAspectMode::Pillarbox4x3);

        state.clear_aspect_override();
        assert_eq!(state.aspect, LegacyAspectMode::WidescreenFit);
    }

    #[test]
    fn widescreen_effective_resolution_and_ui_viewport_match_aspect() {
        let wide_size =
            LegacyResolution::Res800x600.effective_size((1920, 1080), LegacyAspectMode::WidescreenFit);
        assert_eq!(wide_size, (1066, 600));
        let wide_vp = LegacyViewport::new(wide_size, (1920, 1080), LegacyAspectMode::WidescreenFit, (0.0, 0.0));
        let wide_ui = LegacyUiViewport::from_viewport(&wide_vp);
        assert_eq!(wide_ui.aspect, LegacyAspectMode::WidescreenFit);
        assert_eq!(wide_ui.rect, wide_vp.present_rect());
        assert!(wide_ui.rect[0] >= 0.0 && wide_ui.rect[0] <= 1.0);
        assert!(wide_ui.rect[1].abs() < 1e-2);
        assert!((wide_ui.rect[2] - 1920.0).abs() <= 2.0);
        assert!((wide_ui.rect[3] - 1080.0).abs() < 1e-2);
        assert_eq!(wide_ui.ref_size, [1066.0, 600.0]);

        let wide1610_size =
            LegacyResolution::Res800x600.effective_size((1920, 1200), LegacyAspectMode::WidescreenFit);
        assert_eq!(wide1610_size, (960, 600));
        let wide1610_vp =
            LegacyViewport::new(wide1610_size, (1920, 1200), LegacyAspectMode::WidescreenFit, (0.0, 0.0));
        let wide1610_ui = LegacyUiViewport::from_viewport(&wide1610_vp);
        assert_eq!(wide1610_ui.rect, [0.0, 0.0, 1920.0, 1200.0]);
        assert_eq!(wide1610_ui.ref_size, [960.0, 600.0]);

        let uw_size =
            LegacyResolution::Res800x600.effective_size((2560, 1080), LegacyAspectMode::WidescreenFit);
        assert_eq!(uw_size, (1066, 600));
        let uw_vp = LegacyViewport::new(uw_size, (2560, 1080), LegacyAspectMode::WidescreenFit, (0.0, 0.0));
        let uw_ui = LegacyUiViewport::from_viewport(&uw_vp);
        assert_eq!(uw_ui.aspect, LegacyAspectMode::WidescreenFit);
        assert_eq!(uw_ui.rect, uw_vp.present_rect());
        assert!(uw_ui.rect[0] > 300.0);
        assert!(uw_ui.rect[1].abs() < 1e-2);
        assert!((uw_ui.rect[2] - 1920.0).abs() <= 2.0);
        assert!((uw_ui.rect[3] - 1080.0).abs() < 1e-2);
        assert_eq!(uw_ui.ref_size, [1066.0, 600.0]);

        let wide480_size =
            LegacyResolution::Res640x480.effective_size((1920, 1080), LegacyAspectMode::WidescreenFit);
        assert_eq!(wide480_size.1, 480);
        assert!(wide480_size.0 == 853 || wide480_size.0 == 854);
        let wide480_vp =
            LegacyViewport::new(wide480_size, (1920, 1080), LegacyAspectMode::WidescreenFit, (0.0, 0.0));
        let wide480_ui = LegacyUiViewport::from_viewport(&wide480_vp);
        assert_eq!(wide480_ui.rect, wide480_vp.present_rect());
        assert_eq!(wide480_ui.ref_size, [wide480_size.0 as f32, 480.0]);

        let box_size =
            LegacyResolution::Res800x600.effective_size((1920, 1080), LegacyAspectMode::Pillarbox4x3);
        assert_eq!(box_size, (800, 600));
        let box_vp = LegacyViewport::new(box_size, (1920, 1080), LegacyAspectMode::Pillarbox4x3, (0.0, 0.0));
        let box_ui = LegacyUiViewport::from_viewport(&box_vp);
        assert_eq!(box_ui.aspect, LegacyAspectMode::Pillarbox4x3);
        assert!((box_ui.rect[0] - 240.0).abs() < 1e-2);
        assert!((box_ui.rect[2] - 1440.0).abs() < 1e-2);
        assert_eq!(box_ui.ref_size, [800.0, 600.0]);
    }

    #[test]
    fn animdata_lookup_overrides_cof_speed_and_falls_back_when_absent() {
        let mut buckets: Vec<Vec<[u8; ANIMDATA_RECORD_BYTES]>> =
            vec![Vec::new(); ANIMDATA_BUCKETS];
        let mut rec = [0u8; ANIMDATA_RECORD_BYTES];
        rec[..7].copy_from_slice(b"SORNHTH");
        rec[8..12].copy_from_slice(&12u32.to_le_bytes());
        rec[12..16].copy_from_slice(&192i32.to_le_bytes());
        buckets[AnimData::hash_name("SORNHTH") as usize].push(rec);

        let mut raw = Vec::new();
        for b in buckets {
            raw.extend_from_slice(&(b.len() as u32).to_le_bytes());
            for entry in b {
                raw.extend_from_slice(&entry);
            }
        }
        let animdata = AnimData::parse(&raw).expect("valid animdata");
        let rec = animdata.get("sornhth").expect("case-insensitive lookup");
        assert!((rec.fps() - 18.75).abs() < 1e-4);
        assert_eq!(rec.frames_per_dir, 12);
        assert!(animdata.get("MISSING").is_none());

        let short_cof = Cof {
            layer_count: 0,
            frames_per_direction: 8,
            directions: 8,
            box_min_x: 0,
            box_max_x: 0,
            box_min_y: 0,
            box_max_y: 0,
            speed: 256,
            layers: Vec::new(),
            frame_triggers: Vec::new(),
            priority: Vec::new(),
        };
        let (fps, fpd) = resolve_anim_timing_from(&animdata, "sornhth", &short_cof);
        assert!((fps - 18.75).abs() < 1e-4);
        assert_eq!(fpd, 8);
        let (fb_fps, fb_fpd) = resolve_anim_timing_from(&animdata, "MISSING", &short_cof);
        assert!((fb_fps - 25.0).abs() < 1e-4);
        assert_eq!(fb_fpd, 8);
    }

    #[test]
    fn rogue_bonfire_and_ambient_fires_follow_campfire_and_init_modes() {
        let tsv = "\
*ID\tClass\tToken\tFrameDelta0\tFrameDelta1\tFrameDelta2\tCycleAnim0\tCycleAnim1\tCycleAnim2\tStart0\tStart1\tStart2\tLit0\tLit1\tLit2\tRed\tGreen\tBlue\tTrans
29\tBrazier\tBR\t200\t200\t200\t0\t0\t1\t0\t0\t0\t0\t19\t18\t255\t236\t176\t0
37\tTikiTorch1\tTO\t200\t200\t200\t0\t0\t1\t0\t0\t0\t0\t19\t19\t255\t236\t176\t0
39\tRogueBonfire\tRB\t128\t256\t256\t1\t1\t1\t0\t0\t0\t0\t19\t19\t255\t236\t176\t0
48\tRogueTorch1\tT1\t256\t256\t256\t1\t1\t1\t0\t0\t0\t19\t19\t19\t255\t236\t176\t0
162\tFireLarge\tFZ\t0\t256\t256\t0\t0\t1\t0\t0\t10\t0\t18\t19\t255\t255\t255\t0
";
        let objs = parse_objects_table(tsv);
        let bonfire = &objs[&39];
        assert_eq!(bonfire.token, "rb");
        assert!(is_preset_ambient_token(&bonfire.token));
        assert_eq!(env_effect_class(Some("RogueBonfire"), "rb"), Some("RogueBonfire"));
        assert_eq!(env_effect_class(None, "rb"), Some("RogueBonfire"));
        assert_eq!(env_effect_class(Some("TikiTorch1"), "to"), None);

        assert_eq!(preset_ambient_base_mode("to", &objs[&37]), 2);
        assert_eq!(preset_ambient_base_mode("br", &objs[&29]), 2);
        assert_eq!(preset_ambient_base_mode("fz", &objs[&162]), 2);
        assert_eq!(preset_ambient_base_mode("t1", &objs[&48]), 0);
        assert_eq!(objs[&37].light_diameter_for_mode(2), 19.0);
        assert_eq!(objs[&29].light_diameter_for_mode(2), 18.0);

        assert_eq!(parse_clock_start(Some("night,0.5")), Some((TimeOfDay::Night, 0.5)));
        assert_eq!(parse_clock_start(Some("dusk1,0.25")), Some((TimeOfDay::Dusk1, 0.25)));
        assert_eq!(parse_clock_start(None), None);

        let force = campfire::Force::from_env();
        for (slot, expected_rule_mode) in [
            (TimeOfDay::Dawn1, 1u8),
            (TimeOfDay::Dawn2, 1),
            (TimeOfDay::Day, 0),
            (TimeOfDay::Dusk1, 1),
            (TimeOfDay::Dusk2, 1),
            (TimeOfDay::Night, 1),
        ] {
            let clock = GameClock::at(slot, 0.5);
            assert_eq!(campfire::mode(campfire::Force::Rule, &clock) as u8, expected_rule_mode);
            assert_eq!(campfire::mode(campfire::Force::On, &clock), 1);
            assert_eq!(campfire::mode(campfire::Force::Off, &clock), 0);

            let env = EnvObjects::new(Some((slot, 0.5)));
            let expected = campfire::mode(force, &clock) as u8;
            let resolved = resolve_ambient_object_mode(Some("RogueBonfire"), 0, &env);
            assert_eq!(resolved, expected);
            assert_eq!(
                bonfire.light_diameter_for_mode(resolved),
                if resolved == 1 { 19.0 } else { 0.0 }
            );
        }

        assert_eq!(parse_clock_start(Some("day,NaN")), None);
        assert_eq!(parse_clock_start(Some("day,inf")), None);
        assert_eq!(parse_clock_start(Some("day,-inf")), None);
        assert_eq!(parse_clock_start(Some("day,0.25")), Some((TimeOfDay::Day, 0.25)));

        assert_eq!(object_mode_code(1), "op");
        assert_eq!(advance_object_frame(bonfire.mode_def(1), 0.0, 16.0, 20), 0);
        assert_eq!(advance_object_frame(bonfire.mode_def(1), 0.4, 16.0, 20), 10);
        assert_eq!(advance_object_frame(bonfire.mode_def(1), 1.0, 16.0, 20), 5);

        if force == campfire::Force::Rule {
            let mut clock = GameClock::at(TimeOfDay::Day, 0.99);
            let mut env = EnvObjects::new(Some((TimeOfDay::Day, 0.99)));
            assert_eq!(resolve_ambient_object_mode(Some("RogueBonfire"), 0, &env), 0);
            advance_env_clock(&mut clock, &mut env, 20.0);
            assert_eq!(resolve_ambient_object_mode(Some("RogueBonfire"), 0, &env), 1);
            assert_eq!(bonfire.light_diameter_for_mode(1), 19.0);

            let mut dawn_clock = GameClock::at(TimeOfDay::Dawn2, 0.99);
            let mut dawn_env = EnvObjects::new(Some((TimeOfDay::Dawn2, 0.99)));
            assert_eq!(resolve_ambient_object_mode(Some("RogueBonfire"), 0, &dawn_env), 1);
            advance_env_clock(&mut dawn_clock, &mut dawn_env, 20.0);
            assert_eq!(resolve_ambient_object_mode(Some("RogueBonfire"), 0, &dawn_env), 0);
        }
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn casc_legacy_world_view_tables_and_palettes_load() {
        let _ = gamefiles::require();
        let opts = LegacyVideoOptions::default();
        let mut view = LegacyWorldView::open(&opts).expect("open LegacyWorldView");
        for act in 0..5u8 {
            let pl2 = view.ensure_act_palette(act).expect("load act pal.pl2");
            assert_eq!(pl2.apply_light(128, 31), 128);
        }
        for tok in ["am", "so", "ne", "pa", "ba", "dz", "ai"] {
            let (comp, _) = view
                .load_composite_cached("chars", tok, "tn", "hth", &[], None, false)
                .unwrap_or_else(|| panic!("expected hero {tok} composite"));
            assert!(comp.attached_layer_count() >= 4);
        }
        assert!(view.tables.monsters.contains_key(&19), "Fallen row 19");
        assert!(view.tables.monsters.contains_key(&148), "Akara row 148");
        assert!(view.resolve_object_sprite("rb", 0, false).is_some(), "bonfire neutral");
        assert!(view.resolve_object_sprite("rb", 1, false).is_some(), "bonfire burning");
        assert!(view.resolve_object_sprite("to", 2, false).is_some(), "torch burning");
        assert!(view.resolve_object_sprite("br", 2, false).is_some(), "brazier burning");
        assert!(view.missile_for_skill(36).is_some(), "Fire Bolt missile");
        assert!(!view.tables.overlays.is_empty(), "overlay.txt loaded");
        assert!(!view.tables.animdata.is_empty(), "animdata.d2 loaded");
    }
}
