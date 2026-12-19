//! Authentic classic Diablo II gauntlet & vendor/identify cursors rendered crisp
//! via [`crate::draw::Tex::SheetNearest`] from installed `.dc6` cursor sheets.
//!
//! Uses the exact same [`crate::hand_cursor::CursorMode`] and animation state
//! machine (`protate`, `ohand`, `orotate`, `ppress`) as HD mode, switching
//! instantaneously when Legacy 2D mode is toggled.

use crate::assets::Files;
use crate::draw::DrawList;
use crate::hand_cursor::CursorMode;
use crate::legacy_assets::{
    draw_sprite_frame, paths, LegacyUiAssets, LegacyUiFrame, LegacyUiRect, LegacyUiSpace,
};

/// The four classic animated gauntlet cursor DC6 archives matching
/// [`crate::hand_cursor::NAMES`] (`0=protate, 1=ohand, 2=orotate, 3=ppress`).
pub const CLASSIC_CURSOR_CLIPS: [&str; 4] = [
    paths::CURSOR_PROTATE,
    paths::CURSOR_OHAND,
    paths::CURSOR_OROTATE,
    paths::CURSOR_PPRESS,
];

/// Frame count per animated classic cursor clip (`1x8` in D2R CASC).
pub const CLASSIC_CURSOR_FRAMES: usize = 8;

/// Computes the pointer hotspot `(hx, hy)` inside a classic cursor `.dc6` frame.
///
/// Animated classic gauntlet frames (`protate`, `ohand`, `orotate`, `ppress`) store
/// DC6 anchor offsets (`offset_x`, `offset_y`) relative to the fingertip; static
/// cursors (`gaunt.dc6`, `buysell.dc6`) have `(0, 0)` offsets and anchor at their
/// top-left tip `(0, 0)`.
#[inline]
pub const fn classic_cursor_hotspot(frame: &LegacyUiFrame) -> [f32; 2] {
    if frame.offset_x == 0 && frame.offset_y == 0 {
        [0.0, 0.0]
    } else {
        let (ox, oy) = frame.draw_origin();
        [(-ox) as f32, (-oy) as f32]
    }
}

/// Maps an HD 16-frame hand animation `(clip, hd_frame)` onto a classic 8-frame `.dc6` clip.
#[inline]
pub fn map_hd_pose_to_classic(
    clip: usize,
    hd_frame: usize,
    classic_frame_count: usize,
) -> (usize, usize) {
    let clamped_clip = clip.min(CLASSIC_CURSOR_CLIPS.len() - 1);
    if classic_frame_count == 0 {
        return (clamped_clip, 0);
    }
    let scaled = (hd_frame / 2).min(classic_frame_count - 1);
    (clamped_clip, scaled)
}

/// Frame input for [`draw_legacy_cursor`].
#[derive(Clone, Copy, Debug)]
pub struct LegacyCursorInput<'a> {
    pub mode: CursorMode,
    /// Pointer coordinates in output swapchain pixels.
    pub cursor_screen: [f32; 2],
    /// `(clip, frame)` from `hand_cursor::Animation::pose(now)` (HD 16-frame cadence).
    pub hand_pose: (usize, usize),
    /// When `true`, draws static `cursor/gaunt.dc6` instead of the 4 animated clips.
    pub use_static_gauntlet: bool,
    /// Classic `invfile` stem (e.g. `"invhp1"`) when `mode == CursorMode::CarriedItem`.
    pub carried_item_invfile: Option<&'a str>,
    /// Draws carried ethereal item translucent.
    pub carried_item_ethereal: bool,
}

impl Default for LegacyCursorInput<'_> {
    fn default() -> Self {
        Self {
            mode: CursorMode::Hand,
            cursor_screen: [-1.0, -1.0],
            hand_pose: (0, 0),
            use_static_gauntlet: false,
            carried_item_invfile: None,
            carried_item_ethereal: false,
        }
    }
}

/// Unprojects a swapchain cursor point into continuous classic canvas coordinates
/// as long as the pointer lies inside the output window `[0..dst_w, 0..dst_h]`.
/// Keeps the classic cursor smoothly visible even when hovering over 4:3 pillarbox bars.
pub fn screen_cursor_to_legacy(space: &LegacyUiSpace, cursor_screen: [f32; 2]) -> Option<[f32; 2]> {
    let [dst_w, dst_h] = space.dst_size();
    if cursor_screen[0] < 0.0
        || cursor_screen[1] < 0.0
        || cursor_screen[0] >= dst_w
        || cursor_screen[1] >= dst_h
    {
        return None;
    }
    let vp = space.viewport_screen_rect();
    let [sx, sy] = space.scale_xy();
    if sx <= 0.0 || sy <= 0.0 {
        return None;
    }
    Some([
        (cursor_screen[0] - vp.x) / sx,
        (cursor_screen[1] - vp.y) / sy,
    ])
}

/// Draws the active classic `.dc6` cursor (animated gauntlet, static gauntlet,
/// `buysell.dc6` Identify/Repair/Sell/Buy icon, or carried classic item sprite)
/// into `list` via `Tex::SheetNearest`.
///
/// Returns the drawn classic-space [`LegacyUiRect`], or `None` if the pointer lies
/// outside the window or no cursor asset could be loaded.
pub fn draw_legacy_cursor(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    input: &LegacyCursorInput<'_>,
) -> Option<LegacyUiRect> {
    let pos = screen_cursor_to_legacy(space, input.cursor_screen)?;
    let white = [1.0, 1.0, 1.0, 1.0];

    match input.mode {
        CursorMode::CarriedItem => {
            if let Some(invfile) = input.carried_item_invfile
                && let Some(item_spr) = assets.item_sprite(files, invfile)
                && let Some([fw, fh]) = item_spr.size_of(0)
            {
                let tint = if input.carried_item_ethereal {
                    [1.0, 1.0, 1.0, 0.55]
                } else {
                    white
                };
                let draw_pos = [pos[0] - fw * 0.5, pos[1] - fh * 0.5];
                return draw_sprite_frame(list, space, &item_spr, 0, draw_pos, tint);
            }
            // Fallback to static gauntlet if item art is missing
            draw_gauntlet_frame(list, space, assets, files, pos, input.hand_pose, true)
        }
        CursorMode::Identify(_)
        | CursorMode::VendorRepair
        | CursorMode::VendorSell
        | CursorMode::VendorBuy => {
            let frame_idx = input.mode.buysell_frame()? as usize;
            let buysell = assets.sprite(files, paths::CURSOR_BUYSELL)?;
            let clamped = frame_idx.min(buysell.frame_count().saturating_sub(1));
            let frame = buysell.frame(clamped)?;
            let hot = classic_cursor_hotspot(frame);
            draw_sprite_frame(
                list,
                space,
                &buysell,
                clamped,
                [pos[0] - hot[0], pos[1] - hot[1]],
                white,
            )
        }
        CursorMode::Hand => draw_gauntlet_frame(
            list,
            space,
            assets,
            files,
            pos,
            input.hand_pose,
            input.use_static_gauntlet,
        ),
    }
}

fn draw_gauntlet_frame(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    pos_legacy: [f32; 2],
    hand_pose: (usize, usize),
    use_static_gauntlet: bool,
) -> Option<LegacyUiRect> {
    let white = [1.0, 1.0, 1.0, 1.0];
    if !use_static_gauntlet {
        let clip_idx = hand_pose.0.min(CLASSIC_CURSOR_CLIPS.len() - 1);
        if let Some(spr) = assets.sprite(files, CLASSIC_CURSOR_CLIPS[clip_idx]) {
            let (_, frame_idx) = map_hd_pose_to_classic(clip_idx, hand_pose.1, spr.frame_count());
            if let Some(frame) = spr.frame(frame_idx) {
                let hot = classic_cursor_hotspot(frame);
                return draw_sprite_frame(
                    list,
                    space,
                    &spr,
                    frame_idx,
                    [pos_legacy[0] - hot[0], pos_legacy[1] - hot[1]],
                    white,
                );
            }
        }
    }

    let gaunt = assets.sprite(files, paths::CURSOR_GAUNT)?;
    let frame = gaunt.frame(0)?;
    let hot = classic_cursor_hotspot(frame);
    draw_sprite_frame(
        list,
        space,
        &gaunt,
        0,
        [pos_legacy[0] - hot[0], pos_legacy[1] - hot[1]],
        white,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_assets::{LegacyAspectMode, LegacySprite};
    use d2r_legacy::dc6::{Dc6, Dc6Frame};
    use d2r_legacy::palette::Palette;

    struct EmptyFiles;
    impl Files for EmptyFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            Err(format!("missing {rel}"))
        }
    }

    fn make_cursor_sprite(path: &str, count: usize, w: u32, h: u32, ox: i32, oy: i32) -> LegacySprite {
        let frames: Vec<Dc6Frame> = (0..count)
            .map(|_| Dc6Frame {
                flip: false,
                width: w,
                height: h,
                offset_x: ox,
                offset_y: oy,
                pixels: vec![15; (w * h) as usize],
            })
            .collect();
        let dc6 = Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: frames.len() as u32,
            frames,
        };
        LegacySprite::from_dc6(path, &dc6, &Palette::grayscale())
    }

    #[test]
    fn classic_cursor_hotspots_and_pose_mapping_match_dc6_headers() {
        // protate.dc6 frame 0: 30x27, offset=(-1, 24) -> draw_origin=(-1, -3) -> hotspot=(1, 3)
        let protate_frame = LegacyUiFrame {
            src: [0.0, 0.0, 30.0, 27.0],
            width: 30,
            height: 27,
            offset_x: -1,
            offset_y: 24,
            flip: false,
        };
        assert_eq!(classic_cursor_hotspot(&protate_frame), [1.0, 3.0]);

        // gaunt.dc6 / buysell.dc6: offset=(0, 0) -> top-left hotspot (0, 0)
        let gaunt_frame = LegacyUiFrame {
            src: [0.0, 0.0, 34.0, 30.0],
            width: 34,
            height: 30,
            offset_x: 0,
            offset_y: 0,
            flip: false,
        };
        assert_eq!(classic_cursor_hotspot(&gaunt_frame), [0.0, 0.0]);

        // 16-frame HD pose maps cleanly onto 8-frame classic clips
        assert_eq!(map_hd_pose_to_classic(0, 0, 8), (0, 0));
        assert_eq!(map_hd_pose_to_classic(3, 15, 8), (3, 7));
        assert_eq!(map_hd_pose_to_classic(9, 10, 8), (3, 5));
    }

    #[test]
    fn draw_legacy_cursor_emits_nearest_quads_for_hand_buysell_and_carried_item() {
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let assets = LegacyUiAssets::new();
        assets.insert_sprite(
            paths::CURSOR_PROTATE,
            make_cursor_sprite(paths::CURSOR_PROTATE, 8, 30, 27, -1, 24),
        );
        assets.insert_sprite(
            paths::CURSOR_PPRESS,
            make_cursor_sprite(paths::CURSOR_PPRESS, 8, 32, 26, -1, 24),
        );
        assets.insert_sprite(
            paths::CURSOR_GAUNT,
            make_cursor_sprite(paths::CURSOR_GAUNT, 1, 34, 30, 0, 0),
        );
        assets.insert_sprite(
            paths::CURSOR_BUYSELL,
            make_cursor_sprite(paths::CURSOR_BUYSELL, 10, 32, 40, 0, 0),
        );
        assets.insert_sprite(
            &paths::item_dc6_path("invhp1"),
            make_cursor_sprite(&paths::item_dc6_path("invhp1"), 1, 28, 28, 0, 28),
        );

        // Center of 1920x1080 = classic (400, 300)
        let center = [960.0, 540.0];

        // 1. Animated hand (protate)
        let mut list = DrawList::new();
        let r = draw_legacy_cursor(
            &mut list,
            &space,
            &assets,
            &EmptyFiles,
            &LegacyCursorInput {
                mode: CursorMode::Hand,
                cursor_screen: center,
                hand_pose: (0, 4),
                ..Default::default()
            },
        )
        .expect("animated gauntlet drawn");
        assert!((r.x - 399.0).abs() < 1e-3 && (r.y - 297.0).abs() < 1e-3);
        assert_eq!([r.w, r.h], [30.0, 27.0]);
        assert_eq!(list.quads.len(), 1);
        assert!(list.quads[0].tex.is_nearest());

        // 2. Vendor Repair (`buysell.dc6` frame 1)
        list.quads.clear();
        let r = draw_legacy_cursor(
            &mut list,
            &space,
            &assets,
            &EmptyFiles,
            &LegacyCursorInput {
                mode: CursorMode::VendorRepair,
                cursor_screen: center,
                ..Default::default()
            },
        )
        .expect("buysell repair drawn");
        assert!((r.x - 400.0).abs() < 1e-3 && (r.y - 300.0).abs() < 1e-3);
        assert_eq!([r.w, r.h], [32.0, 40.0]);
        assert!(list.quads[0].tex.is_nearest());

        // 3. Carried item centered on pointer, translucent when ethereal
        list.quads.clear();
        let r = draw_legacy_cursor(
            &mut list,
            &space,
            &assets,
            &EmptyFiles,
            &LegacyCursorInput {
                mode: CursorMode::CarriedItem,
                cursor_screen: center,
                carried_item_invfile: Some("invhp1"),
                carried_item_ethereal: true,
                ..Default::default()
            },
        )
        .expect("carried item drawn");
        assert!((r.x - 386.0).abs() < 1e-3 && (r.y - 286.0).abs() < 1e-3);
        assert_eq!([r.w, r.h], [28.0, 28.0]);
        assert!((list.quads[0].tint[3] - 0.55).abs() < 1e-4);
        assert!(list.quads[0].tex.is_nearest());

        // 4. Outside window draws nothing
        list.quads.clear();
        assert_eq!(
            draw_legacy_cursor(
                &mut list,
                &space,
                &assets,
                &EmptyFiles,
                &LegacyCursorInput {
                    cursor_screen: [-5.0, 100.0],
                    ..Default::default()
                },
            ),
            None
        );
        assert!(list.quads.is_empty());
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn casc_load_and_draw_all_classic_cursor_modes() {
        use crate::assets::GameReader;

        let files = GameReader::new().expect("installed D2R game files");
        let assets = LegacyUiAssets::new();
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let center = [960.0, 540.0];

        let modes = [
            CursorMode::Hand,
            CursorMode::Identify(0),
            CursorMode::VendorRepair,
            CursorMode::VendorSell,
            CursorMode::VendorBuy,
            CursorMode::CarriedItem,
        ];
        for (idx, mode) in modes.into_iter().enumerate() {
            let mut list = DrawList::new();
            let drawn = draw_legacy_cursor(
                &mut list,
                &space,
                &assets,
                &files,
                &LegacyCursorInput {
                    mode,
                    cursor_screen: center,
                    hand_pose: (idx % 4, idx * 2),
                    carried_item_invfile: Some("invhp1"),
                    ..Default::default()
                },
            );
            assert!(drawn.is_some(), "mode {mode:?} failed to draw");
            assert_eq!(list.quads.len(), 1);
            assert!(list.quads[0].tex.is_nearest());
        }
        assert!(assets.missing().is_empty(), "missing classic cursor assets: {:?}", assets.missing());
    }
}
