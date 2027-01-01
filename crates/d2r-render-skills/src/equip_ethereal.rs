//! equip round 6: ethereal weapons and shields drawn see-through on the character.
//!
//! - **Rule (PORT, classic).** `GFXUTIL_GetEtherealTransparency` (redivivus 44edd32 `D2Client/Engine/GfxUtil.cpp`
//!   918..1040, PUBLIC legacy code reconstruction): for a player, an ethereal item worn in composit component 5 (right
//!   hand) or 6 (left hand) draws with draw mode 1 (`DRAW_TRANSPARENT`), one in component 7 (shield) with draw mode 2
//!   (`DRAW_LESSTRANSPARENT`). No other component (helm, armor parts) and no ground or inventory model takes it here
//!   (the user's in-game captures: only worn weapons and shields are see-through, ground items look normal).
//! - **Amount.** Classic (SOURCE): the Direct3D renderer turns draw modes 1 / 2 into the vertex alpha 0x80 / 0xC0
//!   with SRCALPHA / INVSRCALPHA blending (redivivus `D2Direct3D/Src/d3dSprite.cpp` `SetDrawModeAndGetAlpha`; the
//!   palette tables of `D2CMP/Draw.cpp` `DRAW_BuildAlphaBlendTables` mix 0x7F / 0x3F for the same modes). HD
//!   (STATIC): the HD unit visibility setter takes the same draw mode
//!   and sets visibility channel 0 to 0.25 / 0.5 / 0.75 / 1.0 for mode 0 / 1 / 2 / 5 at once (no ramp); a Ghostly
//!   champion goes through it with mode 1 (0.5). So the
//!   hands draw at 0.5 and the shield at 0.75. That the HD client passes the ethereal composits' modes through the same
//!   setter is a **HYPOTHESIS** (no installed HD file carries an ethereal amount, round 5 source check); not tuned to
//!   the captures.
//! - **Draw (HD fade path, HYPOTHESIS that ethereal uses it).** The HD renderer draws an instance whose visibility is
//!   below 1 through the Standard fade rows: row 0x800000 writes the item's depth (test + write), row 0x1000000 shades
//!   `ps_models_p` with ALPHA_BLEND = 1 (the opaque request plus the ALPHA_BLEND multiplier, 24) with depth EQUAL and
//!   the weighted blend (`o0 = (colour * CB2[19].z, CB2[19].z) * w`, `o1.a = CB2[19].z`), then the original
//!   transparent resolve. Here: the item's visibility goes into PS CB2[19].z of its copy's bank, the layer depth
//!   pass writes into the scene depth, the weighted pass draws EQUAL into the pooled OIT pair and
//!   `vs/ps_transparent_resolve` composites it (one pass pair after the player's hair, HOST POLICY like the cows'
//!   fur). Not ported: the extra linear-depth dither row 0x20000000 (its consumer is UNRESOLVED) and the
//!   sort-word grouping (all ethereal items form one group).
//!
//! Off switch: `D2R_CLIENT_ETHEREAL=0` (ethereal items draw opaque, as before).

use std::collections::BTreeMap;

use crate::equip::colour::ColourItem;
use crate::frontend_hero::gfx::Items;

pub const ENV: &str = "D2R_CLIENT_ETHEREAL";

/// Whether worn ethereal weapons and shields draw see-through (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// Composit components of the held items (classic `COMPOSIT_*`): right hand, left hand, shield.
pub const RIGHT_HAND: u32 = 5;
pub const LEFT_HAND: u32 = 6;
pub const SHIELD: u32 = 7;

/// The classic draw mode of an ethereal item in composit `slot` (`GFXUTIL_GetEtherealTransparency`): 1 for the
/// hands, 2 for the shield, none elsewhere.
pub fn draw_mode(slot: u32) -> Option<u8> {
    match slot {
        RIGHT_HAND | LEFT_HAND => Some(1),
        SHIELD => Some(2),
        _ => None,
    }
}

/// The classic Direct3D vertex alpha of a draw mode (`SetDrawModeAndGetAlpha`: 0 -> 0x40, 1 -> 0x80, 2 -> 0xC0).
pub fn mode_alpha(mode: u8) -> Option<u8> {
    match mode {
        0 => Some(0x40),
        1 => Some(0x80),
        2 => Some(0xC0),
        _ => None,
    }
}

/// The HD visibility (PS CB2[19].z) of a draw mode (the HD unit visibility setter: 0 -> 0.25, 1 -> 0.5,
/// 2 -> 0.75, 5 -> 1.0). Other modes: None.
pub fn mode_visibility(mode: u8) -> Option<f32> {
    match mode {
        0 => Some(0.25),
        1 => Some(0.5),
        2 => Some(0.75),
        5 => Some(1.0),
        _ => None,
    }
}

/// The visibility of an ethereal copy's draw mode (a mode without an HD value: opaque 1.0).
pub fn visibility(mode: u8) -> f32 {
    mode_visibility(mode).unwrap_or(1.0)
}

/// One unit's translucent composits: composit slot -> draw mode. Covers ethereal weapons/shields (slots 5/6 mode 1,
/// slot 7 mode 2) AND whole-unit `Fade` (state 159, mode 1 across helm/weapons/shields via `combined_mode`).
pub fn unit_slots(items: &Items, worn: &[(String, ColourItem)]) -> BTreeMap<u32, u8> {
    let mut out = BTreeMap::new();
    let unit_mode = worn
        .first()
        .and_then(|(_, item)| unit_see_through_mode(false, &item.unit_states));
    let dual_wield = ["rarm", "larm"].into_iter().all(|target_loc| {
        worn.iter().any(|(l, it)| {
            l == target_loc && items.row(&it.code).is_ok_and(|r| items.types.is(&r.type_code, "weap"))
        })
    });
    for (loc, item) in worn {
        let is_hand = matches!(loc.as_str(), "rarm" | "larm");
        let is_head = loc == "head";
        if !is_hand && !(is_head && unit_mode.is_some()) {
            continue;
        }
        if !item.ethereal && unit_mode.is_none() {
            continue;
        }
        let probe: Vec<(String, String)> = if dual_wield && loc == "larm" {
            let mut v = vec![(item.code.clone(), loc.clone())];
            if let Some((_, rw)) = worn.iter().find(|(l, it)| l == "rarm" && items.row(&it.code).is_ok_and(|r| items.types.is(&r.type_code, "weap"))) {
                v.push((rw.code.clone(), "rarm".to_owned()));
            }
            v
        } else {
            vec![(item.code.clone(), loc.clone())]
        };
        let Ok(comps) = items.worn_components(&probe) else { continue };
        for (slot, c) in comps.iter().enumerate() {
            if *c == 0xFF {
                continue;
            }
            if dual_wield && loc == "larm" && slot == crate::frontend_hero::gfx::RIGHT_HAND {
                continue;
            }
            let item_mode = (item.ethereal && is_hand).then(|| draw_mode(slot as u32)).flatten();
            let slot_ok = matches!(slot as u32, 0 | RIGHT_HAND | LEFT_HAND | SHIELD);
            if slot_ok && let Some(a) = combined_mode(unit_mode, item_mode) {
                out.insert(slot as u32, a);
            }
        }
    }
    out
}

/// Reuse the avatar's weapon and shield selection before reading the flag of the selected hand.
pub(crate) fn held_modes(items: &Items, worn: &[(String, ColourItem)]) -> BTreeMap<String, u8> {
    let unit_mode = worn
        .first()
        .and_then(|(_, item)| unit_see_through_mode(false, &item.unit_states));
    if unit_mode.is_none() && !worn.iter().any(|(loc, item)| item.ethereal && matches!(loc.as_str(), "rarm" | "larm")) {
        return BTreeMap::new();
    }
    let mut hands: Vec<_> = worn.iter().filter(|(loc, _)| matches!(loc.as_str(), "rarm" | "larm"))
        .map(|(loc, item)| (item.code.clone(), loc.clone())).collect();
    // worn_of orders codes within each body location before passing them to hands.
    hands.sort();
    let (weapon, shield) = crate::equip::hands(items, &hands);
    let mut out: BTreeMap<String, u8> = [weapon, shield].into_iter().flatten().filter_map(|code| {
        // hands prefers rarm for both kinds, including when both hands carry the same base code.
        for loc in ["rarm", "larm"] {
            let mut rows = worn.iter().filter(|(slot, item)| slot == loc && item.code == code);
            if let Some(row) = rows.next() {
                // A duplicate placement cannot identify one confirmed item on this socket.
                if rows.next().is_some() {
                    return None;
                }
                let mode = unit_slots(items, std::slice::from_ref(row)).into_values().next()?;
                return Some((code, mode));
            }
        }
        None
    }).collect();
    if let Some(m) = unit_mode
        && let Some((_, head)) = worn.iter().find(|(loc, _)| loc == "head")
        && !head.code.is_empty()
    {
        out.entry(head.code.clone()).or_insert(m);
    }
    out
}

/// states.txt `fade` (row 159: the Assassin's Fade, also cast by Treachery on any class or mercenary).
pub const FADE_STATE: u32 = 159;
/// states.txt `shadowwarrior` (row 119: Shadow Warrior and Shadow Master translucency).
pub const SHADOW_WARRIOR_STATE: u32 = 119;

/// Draw mode of a whole unit drawn see-through (body and every item). A Ghostly champion (0xAC monster-type bit 0x40)
/// takes mode 1 (HD: the unit initializer maps the bit to visibility mode 1; classic: every layer `DRAW_TRANSPARENT`).
/// Units holding `fade` (159) or `shadowwarrior` (119) take mode 1 as well.
pub fn unit_see_through_mode(ghostly: bool, states: &[u32]) -> Option<u8> {
    if ghostly {
        return Some(1);
    }
    (states.contains(&FADE_STATE) || states.contains(&SHADOW_WARRIOR_STATE)).then_some(1)
}

/// The mode of an item on a see-through unit: the lower visibility of the unit's and the item's own (ethereal) mode
/// (the HD consumer takes the per-instance minimum of the visibility channels).
pub fn combined_mode(unit: Option<u8>, item: Option<u8>) -> Option<u8> {
    match (unit, item) {
        (Some(a), Some(b)) => Some(if visibility(a) <= visibility(b) { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// The draw key of an ethereal copy: `key` + `#e<draw mode>`.
pub fn ethereal_key(key: &str, mode: u8) -> String {
    format!("{key}#e{mode}")
}

/// (`key` without its ethereal suffix, the draw mode); no suffix: (key, None).
pub fn split_ethereal(key: &str) -> (&str, Option<u8>) {
    match key.rsplit_once("#e") {
        Some((k, a)) if !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) => match a.parse::<u8>() {
            Ok(a) => (k, Some(a)),
            Err(_) => (key, None),
        },
        _ => (key, None),
    }
}

/// The `ps_models_p` request of the fade row 0x1000000 for an opaque request `base`: ALPHA_BLEND = 1 (`blend` = the
/// ALPHA_BLEND multiplier of the installed container, 24 in 3.3.93847; `ShaderResource::key`).
pub fn weighted_key(base: u32, blend: u32, values: u32) -> Result<u32, String> {
    if blend == 0 || (base / blend) % values.max(1) != 0 {
        return Err(format!("ps_models_p#{base} is not an ALPHA_BLEND = 0 request (multiplier {blend})"));
    }
    Ok(base + blend)
}

/// PS CB2[19].z in the whole28 bank (root16 = PS CB2).
pub const VISIBILITY_AT: usize = 16 * 1536 + 19 * 16 + 8;

/// Writes the visibility into a whole28 bank's PS CB2[19].z.
pub fn apply_visibility(bank: &mut [u8], visibility: f32) -> Result<(), String> {
    let (at, n) = (VISIBILITY_AT, bank.len());
    let b = bank.get_mut(at..at + 4).ok_or_else(|| format!("whole28 bank ({n} B) lacks PS CB2[19]"))?;
    b.copy_from_slice(&visibility.to_le_bytes());
    Ok(())
}

#[cfg(feature = "map-shadow")]
pub use gpu::*;
#[cfg(feature = "map-shadow")]
mod gpu {
    use super::*;
    use crate::map_standard::{StandardPipeline, StandardProgram};
    use serde_json::{Value, json};
    use std::sync::{Arc, mpsc};

    /// The fade rows of one opaque request: the Standard pipeline object whose `pipeline` is the weighted EQUAL row
    /// (the copies bind with it: its layouts, lights and samplers) and the layer depth row (same layouts and VS).
    pub struct Rows {
        pub weighted: Arc<StandardPipeline>,
        pub depth: wgpu::RenderPipeline,
        /// Batch diagnosis only ([`Ethereal::diag`] 1): the weighted row with depth compare Always.
        pub always: wgpu::RenderPipeline,
        pub key: u32,
    }

    /// The compiled rows before they share the main pipeline's lights and samplers ([`Built::share`]).
    pub struct Built(StandardPipeline, wgpu::RenderPipeline, wgpu::RenderPipeline, u32);
    impl Built {
        pub fn share(self, main: &StandardPipeline) -> Rows {
            Rows { weighted: Arc::new(crate::map_cold::variant_body_shared(self.0, main)), depth: self.1, always: self.2, key: self.3 }
        }
    }

    /// Builds the two fade rows over `program` (VS key 0 + the weighted PS of request `key`).
    pub fn rows(device: &wgpu::Device, program: &StandardProgram, key: u32) -> Result<Built, String> {
        let mut base = StandardPipeline::new(device, program).map_err(|e| format!("ps_models_p#{key} Standard object: {e:?}"))?;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let (layouts, _, _) = base.actor_layouts();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("equip ethereal fade rows layout"),
            bind_group_layouts: &[Some(&layouts[0]), Some(&layouts[1])],
            immediate_size: 0,
        });
        let mut vertex = program.vertex.module.clone();
        if crate::map_standard::prez_on() {
            crate::shader_checks::invariant_vertex_position(&mut vertex).map_err(|e| e.to_string())?;
        }
        let vs = crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor { label: Some("equip ethereal VS (original vs_models_v#0)"), source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(vertex)) });
        let ps = crate::shader_checks::game_module(device, wgpu::ShaderModuleDescriptor {
            label: Some("equip ethereal weighted PS (original ps_models_p ALPHA_BLEND=1)"),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(program.fragment.module.clone())),
        });
        let attrs: Vec<wgpu::VertexAttribute> = crate::map_standard::RAW20.iter().enumerate().map(|(i, (f, o))| wgpu::VertexAttribute {
            format: match f {
                d2r_map::renderer_prep::VertexFormat::Snorm16x4 => wgpu::VertexFormat::Snorm16x4,
                d2r_map::renderer_prep::VertexFormat::Snorm8x4 => wgpu::VertexFormat::Snorm8x4,
                _ => wgpu::VertexFormat::Float16x2,
            },
            offset: *o as u64,
            shader_location: i as u32,
        }).collect();
        let weighted_targets = crate::map_hair_weighted::weighted_targets();
        let make = |weighted: bool, always: bool| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if weighted { "equip ethereal row 0x1000000 (weighted, depth EQUAL)" } else { "equip ethereal row 0x800000 (layer depth, test + write)" }),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &vs,
                entry_point: Some(&program.vertex.entry),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 20, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attrs })],
            },
            primitive: crate::map_standard::standard_primitive(false),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::scene_marks::scene_depth_format(device),
                depth_write_enabled: Some(!weighted),
                depth_compare: Some(if always { wgpu::CompareFunction::Always } else if weighted { wgpu::CompareFunction::Equal } else { crate::map_terrain::HOST_DEPTH.compare() }),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            // The layer depth row's fragment is the original's empty instruction body: no fragment stage.
            fragment: weighted.then(|| wgpu::FragmentState { module: &ps, entry_point: Some(&program.fragment.entry), compilation_options: Default::default(), targets: &weighted_targets }),
            multiview_mask: None,
            cache: None,
        });
        let (w, d, a) = (make(true, false), make(false, false), make(true, true));
        if let Some(e) = crate::map_terrain::pollster_block(scope.pop()) {
            return Err(format!("ethereal fade rows ps_models_p#{key}: {e}"));
        }
        base.pipeline = w;
        Ok(Built(base, d, a, key))
    }

    struct Tables {
        items: Items,
        /// [plain (opaque key 0), coloured (opaque key 112)]: (opaque key, weighted program, receipt).
        programs: [(u32, StandardProgram, Value); 2],
    }

    enum StageState {
        Translating(mpsc::Receiver<Result<Tables, String>>),
        Compiling(mpsc::Receiver<Result<[Built; 2], String>>, Option<Items>, Value),
        Ready,
        Withheld,
    }

    /// The units' ethereal composits and the fade rows of the plain and the coloured held item programs.
    pub struct Ethereal {
        stage: StageState,
        items: Option<Items>,
        colours: Arc<BTreeMap<u32, Vec<(String, ColourItem)>>>,
        slots: BTreeMap<u32, BTreeMap<u32, u8>>,
        /// [plain, coloured].
        rows: Option<[Rows; 2]>,
        targets: Option<crate::map_hair_weighted::WeightedTargets>,
        reported: bool,
        /// Batch diagnosis only (set by `bin/client-equip`, never by the client): 0 normal; 1 the weighted row
        /// with depth compare Always and no layer depth row; 2 every ethereal slot forced to mode 2.
        diag: u8,
        /// The last frame's draws: (copy key, coloured program, draws recorded).
        draws: Vec<(String, bool, usize)>,
        pub drawn_last_frame: usize,
        pub note: String,
        pub receipt: Value,
    }

    impl Ethereal {
        /// Starts reading the item tables and translating the weighted requests of keys 0 and `colour_key`.
        pub fn new(root: std::path::PathBuf, colour_key: u32) -> Self {
            let mut s = Self { stage: StageState::Withheld, items: None, colours: Default::default(), slots: BTreeMap::new(), rows: None, targets: None,
                reported: false, diag: 0, draws: vec![], drawn_last_frame: 0, note: String::new(), receipt: json!({}) };
            if !on() {
                s.note = format!("{ENV}=0: ethereal items drawn opaque");
                return s;
            }
            let (tx, rx) = mpsc::channel();
            let spawned = crate::host_jobs::Builder::new().name("equip ethereal".into()).spawn(move || {
                let r = (|| -> Result<Tables, String> {
                    use d2r_assets::source::AssetSource;
                    let mut source = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
                    let items = Items::load(&mut source)?;
                    let mut read = |p: &str| source.read(p).map(|f| f.bytes().to_vec()).map_err(|e| format!("{p}: {e}"));
                    let (vs, ps) = (read(crate::equip::tint::VS_BIN)?, read(crate::equip::tint::PS_BIN)?);
                    let mut one = |base: u32| -> Result<(u32, StandardProgram, Value), String> {
                        let key = weighted_request(&ps, base)?;
                        let (p, r) = crate::equip::tint::program(&vs, &ps, key, &[10, 11, 12, 34, 37])?;
                        Ok((base, p, r))
                    };
                    Ok(Tables { items, programs: [one(0)?, one(colour_key)?] })
                })();
                let _ = tx.send(r);
            });
            match spawned {
                Ok(_) => s.stage = StageState::Translating(rx),
                Err(e) => s.note = format!("WITHHELD (ethereal thread: {e})"),
            }
            s
        }

        /// Advances the threads (non-blocking): the translated programs compile on a thread with a clone of `device`,
        /// then share the lights and samplers of `main`.
        pub fn ready(&mut self, device: &wgpu::Device, main: &StandardPipeline) {
            match &self.stage {
                StageState::Translating(rx) => {
                    let got = match rx.try_recv() {
                        Ok(r) => r,
                        Err(mpsc::TryRecvError::Empty) => return,
                        Err(e) => Err(format!("ethereal thread: {e}")),
                    };
                    let t = match got {
                        Ok(t) => t,
                        Err(e) => return self.withhold(e),
                    };
                    let [(b0, p0, r0), (b1, p1, r1)] = t.programs;
                    let (k0, k1) = (r0["key"].as_u64().unwrap_or(0) as u32, r1["key"].as_u64().unwrap_or(0) as u32);
                    let receipt = json!({"plain": {"opaque": b0, "program": r0}, "coloured": {"opaque": b1, "program": r1}});
                    let (tx, rx) = mpsc::channel();
                    let device = device.clone();
                    let spawned = crate::host_jobs::Builder::new().name("equip ethereal compile".into()).spawn(move || {
                        let _ = tx.send(rows(&device, &p0, k0).and_then(|a| Ok([a, rows(&device, &p1, k1)?])));
                    });
                    match spawned {
                        Ok(_) => self.stage = StageState::Compiling(rx, Some(t.items), receipt),
                        Err(e) => self.withhold(format!("compile thread: {e}")),
                    }
                }
                StageState::Compiling(rx, ..) => {
                    let got = match rx.try_recv() {
                        Ok(r) => r,
                        Err(mpsc::TryRecvError::Empty) => return,
                        Err(e) => Err(format!("compile thread: {e}")),
                    };
                    let StageState::Compiling(_, items, receipt) = std::mem::replace(&mut self.stage, StageState::Ready) else { return };
                    match got {
                        Ok(built) => {
                            let rows = built.map(|b| b.share(main));
                            println!("world equip ethereal fade rows ready: weighted keys {} / {} (visibility = HD draw-mode table, hands 0.5 / shield 0.75; HYPOTHESIS that ethereal uses it)", rows[0].key, rows[1].key);
                            self.items = items;
                            self.rows = Some(rows);
                            self.slots.clear();
                            self.receipt = receipt;
                        }
                        Err(e) => self.withhold(e),
                    }
                }
                StageState::Ready | StageState::Withheld => {}
            }
        }

        fn withhold(&mut self, e: String) {
            self.note = format!("WITHHELD ({e})");
            println!("world equip ethereal {}", self.note);
            self.stage = StageState::Withheld;
        }

        pub fn set_colours(&mut self, colours: Arc<BTreeMap<u32, Vec<(String, ColourItem)>>>) {
            if !Arc::ptr_eq(&self.colours, &colours) && *self.colours != *colours {
                self.slots.clear();
            }
            self.colours = colours;
        }

        /// Batch diagnosis only (see the `diag` field).
        pub fn diag(&mut self, diag: u8) {
            if self.diag != diag {
                self.slots.clear();
            }
            self.diag = diag;
        }

        pub fn is_ready(&self) -> bool {
            self.rows.is_some()
        }

        /// Unit `id`'s ethereal composits (slot -> draw mode; empty until ready or without colour inputs).
        pub fn slots(&mut self, id: u32) -> &BTreeMap<u32, u8> {
            if !self.slots.contains_key(&id) {
                let s = match (&self.items, self.colours.get(&id)) {
                    (Some(i), Some(w)) if self.diag == 2 => unit_slots(i, w).into_keys().map(|k| (k, 2)).collect(),
                    (Some(i), Some(w)) => unit_slots(i, w),
                    _ => BTreeMap::new(),
                };
                self.slots.insert(id, s);
            }
            &self.slots[&id]
        }

        /// The fade rows of a held item copy (`coloured`: its opaque request is the colour key).
        pub fn rows(&self, coloured: bool) -> Option<&Rows> {
            self.rows.as_ref().map(|r| &r[usize::from(coloured)])
        }

        /// The avatar's held draw modes come from the same confirmed inputs as the other units' slots.
        pub(crate) fn avatar_modes(&self, id: u32) -> BTreeMap<String, u8> {
            let (Some(items), Some(worn)) = (&self.items, self.colours.get(&id)) else { return BTreeMap::new() };
            let mut modes = held_modes(items, worn);
            if self.diag == 2 {
                for mode in modes.values_mut() {
                    *mode = 2;
                }
            }
            modes
        }

        /// The layer depth and weighted rows of `draws` (each: the copy's models and its rows) and the original resolve
        /// into `hdr`. Returns the draws recorded (0: nothing ethereal this frame, no pass).
        #[cfg(feature = "map-particles")]
        #[allow(clippy::too_many_arguments)]
        pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, hdr: &wgpu::Texture, hdr_view: &wgpu::TextureView,
            depth: &wgpu::TextureView, draws: &[(&str, &crate::map_actor::ModelInstances, bool)]) -> Result<usize, String>
        {
            self.drawn_last_frame = 0;
            self.draws.clear();
            let Some(rows) = self.rows.as_ref() else { return Ok(0) };
            if draws.is_empty() {
                return Ok(0);
            }
            let extent = [hdr.width(), hdr.height()];
            if self.targets.as_ref().is_none_or(|t| t.extent != extent) {
                let wgsl = crate::map_hair_weighted::resolve_wgsl().map_err(|e| format!("transparent resolve: {e}"))?;
                self.targets = Some(crate::map_hair_weighted::WeightedTargets::new(device, queue, extent, (&wgsl.0, &wgsl.1, &wgsl.2)).map_err(|e| e.to_string())?);
            }
            let t = self.targets.as_ref().ok_or("weighted targets")?;
            let mut n = 0;
            if self.diag != 1 {
                // Row 0x800000: each ethereal item's own depth (test + write) in the scene depth.
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("equip ethereal layer depth 0x800000"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }), stencil_ops: None }),
                    ..Default::default()
                });
                for (_, models, coloured) in draws {
                    models.record_with(&mut pass, Some(&rows[usize::from(*coloured)].depth));
                }
            }
            {
                // Row 0x1000000: weighted colour, depth EQUAL, into the OIT pair.
                let colour = |view, clear| Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store } });
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("equip ethereal weighted 0x1000000"),
                    color_attachments: &[colour(&t.sum_view, wgpu::Color::TRANSPARENT), colour(&t.reveal_view, wgpu::Color::WHITE)],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: depth, depth_ops: None, stencil_ops: None }),
                    ..Default::default()
                });
                for (key, models, coloured) in draws {
                    let always = (self.diag == 1).then(|| &rows[usize::from(*coloured)].always);
                    let d = models.record_with(&mut pass, always);
                    self.draws.push((key.to_string(), *coloured, d));
                    n += d;
                }
            }
            t.resolve.encode(encoder, hdr, hdr_view).map_err(|e| e.to_string())?;
            if !self.reported {
                println!("world equip ethereal: {n} draws, layer depth 0x800000 + weighted 0x1000000 + original transparent resolve ({})", t.source);
                self.reported = true;
            }
            self.drawn_last_frame = n;
            Ok(n)
        }

        pub fn report(&self) -> Value {
            json!({"on": on(), "ready": self.is_ready(), "note": self.note, "programs": self.receipt, "drawnLastFrame": self.drawn_last_frame, "diag": self.diag,
                "draws": self.draws.iter().map(|(k, c, d)| json!({"key": k, "coloured": c, "draws": d})).collect::<Vec<_>>(),
                "units": self.slots.iter().map(|(id, s)| (id.to_string(), s.iter().map(|(k, a)| format!("{k}: mode {a} visibility {:.2}", visibility(*a))).collect::<Vec<_>>())).collect::<BTreeMap<_, _>>()})
        }
    }

    /// The weighted request of an opaque `ps_models_p` request `base` in the installed container `ps`.
    pub fn weighted_request(ps: &[u8], base: u32) -> Result<u32, String> {
        let meta = d2r_assets::shader_container::ShaderResource::parse(ps).map_err(|e| e.to_string())?;
        let sym = meta.symbols.iter().find(|s| s.name == "ALPHA_BLEND").ok_or("ps_models_p has no ALPHA_BLEND symbol")?;
        let blend = meta.key(&[("ALPHA_BLEND", "1")]).map_err(|e| e.to_string())?;
        if blend != sym.multiplier {
            return Err(format!("ALPHA_BLEND=1 request {blend} != multiplier {}", sym.multiplier));
        }
        weighted_key(base, blend, sym.values.len() as u32)
    }
}
