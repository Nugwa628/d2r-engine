//! Gameplay screen-edge holders from `panelborderspanelhd.json` (HD) and `panelborderspanel.json` (Classic 600p `800BorderFrame`).

use crate::{
    assets::{Assets, SheetRef, UiMode},
    draw::Rect,
    jsonc,
    ui::{LAYOUT_HEIGHT, Ui},
};
use serde_json::Value;

const LAYOUT: &str = "panelborderspanelhd.json";
const CLASSIC_LAYOUT: &str = "panelborderspanel.json";
const CLASSIC_FILENAME: &str = "PANEL/800BorderFrame";
const CLASSIC_LEFT_START: u32 = 0;
const CLASSIC_LEFT_POSITIONS: [[f32; 2]; 5] = [
    [0., -3.],
    [256., -193.],
    [0., 228.],
    [0., 297.],
    [256., 297.],
];
const CLASSIC_RIGHT_START: u32 = 5;
const CLASSIC_RIGHT_POSITIONS: [[f32; 2]; 5] = [
    [400., -193.],
    [544., -3.],
    [713., 228.],
    [544., 297.],
    [400., 297.],
];
const CLASSIC_BASE_WIDTH: f32 = 800.0;
const CLASSIC_CATCHER_W: f32 = 400.0;
const CLASSIC_CATCHER_H: f32 = 552.0;

struct Edge {
    anchor: [f32; 2],
    offset: [f32; 2],
    image_scale: f32,
    sheet: Option<SheetRef>,
    catcher: jsonc::LRect,
    catcher_scale: f32,
}

struct ClassicBorders {
    filename: String,
    left_start_frame: u32,
    left_positions: Vec<[f32; 2]>,
    right_start_frame: u32,
    right_positions: Vec<[f32; 2]>,
}

impl ClassicBorders {
    fn fallback() -> Self {
        Self {
            filename: CLASSIC_FILENAME.to_string(),
            left_start_frame: CLASSIC_LEFT_START,
            left_positions: CLASSIC_LEFT_POSITIONS.to_vec(),
            right_start_frame: CLASSIC_RIGHT_START,
            right_positions: CLASSIC_RIGHT_POSITIONS.to_vec(),
        }
    }

    fn parse(layout: &Value, profile: &jsonc::Profile) -> Option<Self> {
        if layout.get("type")?.as_str()? != "BordersPanel" {
            return None;
        }
        let fields = profile.resolve(layout.get("fields")?);
        let filename = fields
            .get("filename")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(CLASSIC_FILENAME)
            .to_string();
        let positions = |key: &str, default: &[[f32; 2]]| -> Vec<[f32; 2]> {
            fields
                .get(key)
                .and_then(Value::as_array)
                .filter(|arr| !arr.is_empty())
                .map(|arr| arr.iter().map(|entry| jsonc::xy_of(Some(entry))).collect())
                .unwrap_or_else(|| default.to_vec())
        };
        Some(Self {
            filename,
            left_start_frame: jsonc::num(fields.get("leftStartFrame")).map_or(CLASSIC_LEFT_START, |n| n.max(0.) as u32),
            left_positions: positions("leftPositions", &CLASSIC_LEFT_POSITIONS),
            right_start_frame: jsonc::num(fields.get("rightStartFrame")).map_or(CLASSIC_RIGHT_START, |n| n.max(0.) as u32),
            right_positions: positions("rightPositions", &CLASSIC_RIGHT_POSITIONS),
        })
    }
}

pub struct PanelBorders {
    edges: Option<[Edge; 2]>,
    classic: ClassicBorders,
}

impl PanelBorders {
    pub fn load(assets: &Assets) -> Option<Self> {
        let hd_layout = assets.layout(LAYOUT);
        let edges = (hd_layout.get("type").and_then(Value::as_str) == Some("BordersPanel"))
            .then(|| {
                let edge = |anchor, image, catcher| {
                    let node = jsonc::find(&hd_layout, anchor)?;
                    let fields = assets.profile.resolve(node.get("fields")?);
                    let image = jsonc::fields(node, &assets.profile, image)?;
                    let catcher = jsonc::fields(node, &assets.profile, catcher)?;
                    Some(Edge {
                        anchor: jsonc::xy_of(fields.get("anchor")),
                        offset: jsonc::xy_of(image.get("rect")),
                        image_scale: jsonc::rect_scale(image.get("rect")),
                        sheet: assets.sheet(image.get("filename")?.as_str()?),
                        catcher: jsonc::rect_of(catcher.get("rect")),
                        catcher_scale: jsonc::rect_scale(catcher.get("rect")),
                    })
                };
                Some([
                    edge("LeftAnchor", "LeftBorderImage", "LeftClickCatcher")?,
                    edge("RightAnchor", "RightBorderImage", "RightClickCatcher")?,
                ])
            })
            .flatten();
        let classic_layout = assets.layout(CLASSIC_LAYOUT);
        let parsed_classic = ClassicBorders::parse(&classic_layout, &assets.profile_sd);
        if edges.is_none() && parsed_classic.is_none() {
            return None;
        }
        Some(Self {
            edges,
            classic: parsed_classic.unwrap_or_else(ClassicBorders::fallback),
        })
    }

    /// Visible HD click catchers before drawing, in half-open output pixels.
    pub fn catchers(&self, [w, h]: [u32; 2], open: [bool; 2]) -> [Option<Rect>; 2] {
        let Some(edges) = &self.edges else {
            return [None, None];
        };
        let (w, h) = (w as f32, h as f32);
        let scale = h / LAYOUT_HEIGHT;
        let output = Rect::new(0., 0., w, h);
        std::array::from_fn(|side| {
            let edge = &edges[side];
            if !open[side] || edge.sheet.is_none() {
                return None;
            }
            let r = edge.catcher;
            let x = edge.anchor[0] * w + r.x * scale;
            let y = edge.anchor[1] * h + r.y * scale;
            let size_scale = scale * edge.catcher_scale;
            let hit = Rect::new(x, y, r.w * size_scale, r.h * size_scale).intersect(&output);
            (hit.w > 0. && hit.h > 0.).then_some(hit)
        })
    }

    /// Mode-aware visible click catchers before drawing, in half-open output pixels.
    pub fn catchers_in_mode(&self, mode: UiMode, extent: [u32; 2], open: [bool; 2]) -> [Option<Rect>; 2] {
        match mode {
            UiMode::Hd => self.catchers(extent, open),
            UiMode::Classic { viewport, ref_size } => {
                if !mode.is_classic_600p() {
                    return [None, None];
                }
                let scale = mode.scale();
                let dx = (ref_size[0] - CLASSIC_BASE_WIDTH).max(0.0);
                let catcher = |x: f32| {
                    let hit = Rect::new(
                        viewport.x + x * scale,
                        viewport.y,
                        CLASSIC_CATCHER_W * scale,
                        CLASSIC_CATCHER_H * scale,
                    )
                    .intersect(&viewport);
                    (hit.w > 0. && hit.h > 0.).then_some(hit)
                };
                [
                    open[0].then(|| catcher(0.0)).flatten(),
                    open[1].then(|| catcher(CLASSIC_CATCHER_W + dx)).flatten(),
                ]
            }
        }
    }

    fn draw_classic_side(
        ui: &mut Ui<'_>,
        sheet: &SheetRef,
        viewport: Rect,
        scale: f32,
        dx: f32,
        start_frame: u32,
        positions: &[[f32; 2]],
    ) {
        for (i, &[px, py]) in positions.iter().enumerate() {
            let frame = start_frame + i as u32;
            let (fw, fh) = sheet.frame_size(frame);
            // Classic 800BorderFrame offsets are authored relative to 256px DC6 tile bottoms.
            let top_y = py + 256.0 - fh as f32;
            let area = Rect::new(
                viewport.x + (px + dx) * scale,
                viewport.y + top_y * scale,
                fw as f32 * scale,
                fh as f32 * scale,
            );
            ui.image_in(sheet, frame, area, [1.; 4]);
        }
    }

    /// Draw below the HUD and side windows. Return the visible catchers in output pixels for world picking only.
    pub fn draw(&self, ui: &mut Ui<'_>, open: [bool; 2]) -> [Option<Rect>; 2] {
        match ui.mode {
            UiMode::Hd => {
                if let Some(edges) = &self.edges {
                    let output = Rect::new(0., 0., ui.w, ui.h);
                    for (edge, open) in edges.iter().zip(open) {
                        if !open {
                            continue;
                        }
                        let Some(sheet) = &edge.sheet else { continue };
                        let [x, y] = ui.anchored(edge.anchor, edge.offset);
                        let scale = ui.scale * edge.image_scale;
                        let area = Rect::new(x, y, sheet.frame_w as f32 * scale, sheet.h as f32 * scale);
                        ui.push_clip(output);
                        ui.image_in(sheet, 0, area, [1.; 4]);
                        ui.pop_clip();
                    }
                }
                self.catchers([ui.w as u32, ui.h as u32], open)
            }
            UiMode::Classic { viewport, ref_size } => {
                if !ui.mode.is_classic_600p() {
                    return [None, None];
                }
                if (open[0] || open[1])
                    && let Some(sheet) = ui.sheet(&self.classic.filename)
                {
                    let scale = ui.scale;
                    let dx = (ref_size[0] - CLASSIC_BASE_WIDTH).max(0.0);
                    ui.push_clip(viewport);
                    if open[0] {
                        Self::draw_classic_side(
                            ui,
                            &sheet,
                            viewport,
                            scale,
                            0.0,
                            self.classic.left_start_frame,
                            &self.classic.left_positions,
                        );
                    }
                    if open[1] {
                        Self::draw_classic_side(
                            ui,
                            &sheet,
                            viewport,
                            scale,
                            dx,
                            self.classic.right_start_frame,
                            &self.classic.right_positions,
                        );
                    }
                    ui.pop_clip();
                }
                self.catchers_in_mode(ui.mode, [ui.w as u32, ui.h as u32], open)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        assets::{GameReader, Sheet},
        dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test},
        jsonc::Profile,
        panel_slots::{Decision, KeepReason, OpenPanel, PanelKind, PanelSlots, layout_width},
        text::Fonts,
        ui::{Input, UiState},
    };
    use serde_json::json;
    use std::collections::HashMap;

    fn classic_border_sheet() -> Sheet {
        let pal = BgrPalette::fallback();
        let dims = [
            (256u32, 256u32),
            (144, 66),
            (85, 231),
            (256, 71),
            (145, 71),
            (145, 66),
            (256, 256),
            (87, 231),
            (256, 71),
            (145, 71),
        ];
        let bufs: Vec<Vec<u8>> = dims.iter().enumerate().map(|(i, &(w, h))| vec![(i + 1) as u8; (w * h) as usize]).collect();
        let frames: Vec<(u32, u32, &[u8])> = dims.iter().zip(&bufs).map(|(&(w, h), b)| (w, h, b.as_slice())).collect();
        let dc6 = encode_dc6_for_test(&frames);
        decode_dc6_sheet("panel/800borderframe.dc6", &dc6, &pal).unwrap()
    }

    fn minimal_hd_layout() -> Value {
        json!({
            "type": "BordersPanel",
            "name": "PanelBordersPanel",
            "children": [
                {
                    "type": "Widget", "name": "LeftAnchor",
                    "fields": { "anchor": { "x": 0.0, "y": 0.0 } },
                    "children": [
                        { "type": "ImageWidget", "name": "LeftBorderImage", "fields": { "rect": { "x": 0, "y": 0 }, "filename": "SidePanel_L" } },
                        { "type": "ClickCatcherWidget", "name": "LeftClickCatcher", "fields": { "rect": { "x": 0, "y": 0, "width": 954, "height": 2160 } } }
                    ]
                },
                {
                    "type": "Widget", "name": "RightAnchor",
                    "fields": { "anchor": { "x": 1.0, "y": 0.0 } },
                    "children": [
                        { "type": "ImageWidget", "name": "RightBorderImage", "fields": { "rect": { "x": -732, "y": 0 }, "filename": "SidePanel_R" } },
                        { "type": "ClickCatcherWidget", "name": "RightClickCatcher", "fields": { "rect": { "x": -732, "y": 0, "width": 732, "height": 2160 } } }
                    ]
                }
            ]
        })
    }

    #[test]
    fn classic_800_border_frame_draws_and_catches_across_600p_and_480p_resolutions() {
        let assets = Assets::synthetic(Profile::default(), Vec::new(), HashMap::new());
        assets.insert_layout(LAYOUT, minimal_hd_layout());
        assets.insert_sheet("SidePanel_L", Sheet::solid("sidepanel_l", 739, 2160, 1, [80, 70, 60, 255]));
        assets.insert_sheet("SidePanel_R", Sheet::solid("sidepanel_r", 732, 2160, 1, [80, 70, 60, 255]));

        // Absent panelborderspanel.json falls back to the verified 10-frame geometry and loads DC6 lazily.
        let borders = PanelBorders::load(&assets).expect("load with classic fallback");
        assert!(!assets.missing.borrow().iter().any(|m| m.contains("800borderframe")));

        let mut fonts = Fonts::empty_for_test();
        let mut state = UiState::default();
        let input = Input::default();
        {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let _ = borders.draw(&mut ui, [true, true]);
            assert!(!assets.missing.borrow().iter().any(|m| m.contains("800borderframe")));
        }

        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        assets.insert_sheet_for(mode_800, CLASSIC_FILENAME, classic_border_sheet());
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-2, "{a} vs {b}");

        for (ref_size, dx) in [([800., 600.], 0.), ([1066., 600.], 266.), ([960., 600.], 160.)] {
            let vp = Rect::new(0., 0., ref_size[0], ref_size[1]);
            let mode = UiMode::classic(vp, ref_size);
            let w = ref_size[0] as u32;
            let h = ref_size[1] as u32;

            for open in [[false, false], [true, false], [false, true], [true, true]] {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h).with_mode(mode);
                let catchers = borders.draw(&mut ui, open);
                assert_eq!(catchers, borders.catchers_in_mode(mode, [w, h], open));
                let (list, _, consumed) = ui.finish();
                assert!(!consumed);

                let expected_left = open[0].then_some(Rect::new(0., 0., 400., 552.));
                let expected_right = open[1].then_some(Rect::new(400. + dx, 0., 400., 552.));
                assert_eq!(catchers, [expected_left, expected_right], "{ref_size:?} {open:?}");

                if dx > 0. {
                    let mid = [ref_size[0] * 0.5, 300.];
                    assert!(catchers.into_iter().flatten().all(|r| !r.contains(mid)), "center gap open at {ref_size:?}");
                }
                for wing in [[40., 570.], [ref_size[0] - 40., 570.]] {
                    assert!(catchers.into_iter().flatten().all(|r| !r.contains(wing)), "bottom wing open at {ref_size:?}");
                }

                let mut want_dsts: Vec<[f32; 4]> = Vec::new();
                if open[0] {
                    want_dsts.extend([
                        [0., 0., 256., 253.],
                        [256., 0., 144., 63.],
                        [0., 253., 85., 231.],
                        [0., 482., 256., 71.],
                        [256., 482., 145., 71.],
                    ]);
                }
                if open[1] {
                    want_dsts.extend([
                        [400. + dx, 0., 145., 63.],
                        [544. + dx, 0., 256., 253.],
                        [713. + dx, 253., 87., 231.],
                        [544. + dx, 482., 256., 71.],
                        [400. + dx, 482., 145., 71.],
                    ]);
                }
                assert_eq!(list.quads.len(), want_dsts.len(), "{ref_size:?} {open:?}");
                for (q, want) in list.quads.iter().zip(&want_dsts) {
                    for k in 0..4 {
                        near(q.dst[k], want[k]);
                    }
                }
            }
        }

        // Scaled pillarbox 800x600 inside 1920x1080 transforms catchers into the pillarbox viewport.
        let pb_vp = Rect::new(240., 0., 1440., 1080.);
        let pb_mode = UiMode::classic(pb_vp, [800., 600.]);
        let pb_catchers = borders.catchers_in_mode(pb_mode, [1920, 1080], [true, true]);
        near(pb_catchers[0].unwrap().x, 240.);
        near(pb_catchers[0].unwrap().w, 400. * 1.8);
        near(pb_catchers[0].unwrap().h, 552. * 1.8);
        near(pb_catchers[1].unwrap().x, 240. + 400. * 1.8);
        near(pb_catchers[1].unwrap().w, 400. * 1.8);

        // 480p class (640x480 and 853x480) draws no border frames and returns no catchers.
        for ref_size in [[640., 480.], [853., 480.]] {
            let mode = UiMode::classic(Rect::new(0., 0., ref_size[0], ref_size[1]), ref_size);
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, ref_size[0] as u32, ref_size[1] as u32).with_mode(mode);
            assert_eq!(borders.draw(&mut ui, [true, true]), [None, None]);
            assert_eq!(borders.catchers_in_mode(mode, [ref_size[0] as u32, ref_size[1] as u32], [true, true]), [None, None]);
            assert!(ui.finish().0.quads.is_empty());
        }

        // Explicit panelborderspanel.json loads without needing the HD layout.
        let classic_only = Assets::synthetic(Profile::default(), Vec::new(), HashMap::new());
        classic_only.insert_layout(
            CLASSIC_LAYOUT,
            json!({
                "type": "BordersPanel",
                "name": "PanelBordersPanel",
                "fields": {
                    "filename": "PANEL/800BorderFrame",
                    "leftStartFrame": 0,
                    "leftPositions": [
                        { "x": 0, "y": -3 },
                        { "x": 256, "y": -193 },
                        { "x": 0, "y": 228 },
                        { "x": 0, "y": 297 },
                        { "x": 256, "y": 297 }
                    ],
                    "rightStartFrame": 5,
                    "rightPositions": [
                        { "x": 400, "y": -193 },
                        { "x": 544, "y": -3 },
                        { "x": 713, "y": 228 },
                        { "x": 544, "y": 297 },
                        { "x": 400, "y": 297 }
                    ]
                }
            }),
        );
        let parsed = PanelBorders::load(&classic_only).expect("classic-only layout loads");
        assert_eq!(parsed.catchers([1920, 1080], [true, true]), [None, None]);
        let wide_mode = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);
        assert_eq!(
            parsed.catchers_in_mode(wide_mode, [1066, 600], [true, true]),
            [Some(Rect::new(0., 0., 400., 552.)), Some(Rect::new(666., 0., 400., 552.))]
        );
    }

    #[test]
    fn installed_holders_follow_open_slots_and_resize_without_covering_the_scene() {
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let borders = PanelBorders::load(&assets).unwrap();
        let (slots, _) = PanelSlots::load(&assets);
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        for [w, h] in [[1920, 1080], [1440, 810], [2560, 1080]] {
            let width = layout_width(w as f32, h as f32);
            for (opening, already) in [(PanelKind::Character, PanelKind::Inventory), (PanelKind::Inventory, PanelKind::Character)] {
                assert_eq!(slots.decide_one(opening, OpenPanel { kind: already, modal: false }, width), Decision::Keep(KeepReason::Separate));
            }
            for open in [[false, false], [true, false], [false, true], [true, true]] {
                let input = Input { cursor: [0., 0.], pressed: true, down: true, ..Default::default() };
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let scale = ui.scale;
                let catchers = borders.draw(&mut ui, open);
                let (list, _, consumed) = ui.finish();
                let right_x = w as f32 - 732. * scale;
                assert_eq!(catchers, [
                    open[0].then_some(Rect::new(0., 0., 954. * scale, h as f32)),
                    open[1].then_some(Rect::new(right_x, 0., 732. * scale, h as f32)),
                ]);
                assert!(catchers.into_iter().flatten().all(|r| !r.contains([w as f32 * 0.5, h as f32 * 0.5])));
                assert!(!consumed, "a holder is not an interactive window widget");
                let mut quads = list.quads.iter();
                if open[0] {
                    let q = quads.next().unwrap();
                    assert_eq!(q.dst, [0., 0., 739. * scale, h as f32]);
                    assert!(matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name.ends_with("/sidepanel_l.sprite")));
                }
                if open[1] {
                    let q = quads.next().unwrap();
                    assert_eq!(q.dst, [right_x, 0., 732. * scale, h as f32]);
                    assert!(matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name.ends_with("/sidepanel_r.sprite")));
                }
                assert!(quads.next().is_none());
            }
        }
    }

    #[test]
    fn installed_classic_800_border_frame_loads_and_shifts_on_widescreen() {
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let borders = PanelBorders::load(&assets).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let input = Input::default();

        let mode = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1066, 600).with_mode(mode);
        let catchers = borders.draw(&mut ui, [true, true]);
        let (list, _, consumed) = ui.finish();
        assert!(!consumed);
        assert_eq!(catchers, [Some(Rect::new(0., 0., 400., 552.)), Some(Rect::new(666., 0., 400., 552.))]);
        assert_eq!(list.quads.len(), 10);
        assert!(list.quads.iter().all(|q| matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name.ends_with("/800borderframe.dc6"))));
        assert_eq!(list.quads[0].dst, [0., 0., 256., 253.]);
        assert_eq!(list.quads[5].dst, [666., 0., 145., 63.]);
        assert_eq!(list.quads[6].dst, [810., 0., 256., 253.]);
    }
}
