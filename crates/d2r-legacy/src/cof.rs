//! Classic Diablo II COF composite animation parser and multi-layer actor assembler
//! (`data/global/{chars,monsters,objects}/**/cof/*.cof`).

use crate::cache::LegacyAssetCache;
use crate::dcc::{Dcc, DccFrame};
use crate::palette::PalShift;
use crate::{read_i32_le, LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::sync::Arc;

const COF_HEADER_SIZE: usize = 28;
const COF_LAYER_SIZE: usize = 9;

/// Classic Diablo II composite body-part / equipment layer identifiers (`0..=15`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Component {
    Hd = 0,
    Tr = 1,
    Lg = 2,
    Ra = 3,
    La = 4,
    Rh = 5,
    Lh = 6,
    Sh = 7,
    S1 = 8,
    S2 = 9,
    S3 = 10,
    S4 = 11,
    S5 = 12,
    S6 = 13,
    S7 = 14,
    S8 = 15,
}

impl Component {
    /// Total number of classic component slots (`HD..=S8`).
    pub const COUNT: usize = 16;

    /// Converts a raw COF component byte (`0..=15`) to a [`Component`].
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Hd,
            1 => Self::Tr,
            2 => Self::Lg,
            3 => Self::Ra,
            4 => Self::La,
            5 => Self::Rh,
            6 => Self::Lh,
            7 => Self::Sh,
            8 => Self::S1,
            9 => Self::S2,
            10 => Self::S3,
            11 => Self::S4,
            12 => Self::S5,
            13 => Self::S6,
            14 => Self::S7,
            15 => Self::S8,
            _ => return None,
        })
    }

    /// Lowercase 2-character asset directory/filename token (`"hd"`, `"tr"`, ..., `"s8"`).
    pub const fn code(self) -> &'static str {
        match self {
            Self::Hd => "hd",
            Self::Tr => "tr",
            Self::Lg => "lg",
            Self::Ra => "ra",
            Self::La => "la",
            Self::Rh => "rh",
            Self::Lh => "lh",
            Self::Sh => "sh",
            Self::S1 => "s1",
            Self::S2 => "s2",
            Self::S3 => "s3",
            Self::S4 => "s4",
            Self::S5 => "s5",
            Self::S6 => "s6",
            Self::S7 => "s7",
            Self::S8 => "s8",
        }
    }
}

/// Classic Diablo II COF translucent draw-effect codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CofDrawEffect {
    Opaque,
    Alpha75,
    Alpha50,
    Alpha25,
    Additive,
    Luminance,
    BrightAlpha,
    Darken,
}

impl CofDrawEffect {
    pub fn from_flags(override_translucent: bool, raw_effect: u8) -> Self {
        if !override_translucent {
            return Self::Opaque;
        }
        match raw_effect {
            0 => Self::Alpha75,
            1 => Self::Alpha50,
            2 => Self::Alpha25,
            3 => Self::Additive,
            4 => Self::Luminance,
            5 => Self::BrightAlpha,
            6 => Self::Darken,
            _ => Self::Alpha50,
        }
    }
}

/// Descriptor for a single body-part layer inside a COF file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CofLayer {
    pub component: Component,
    pub shadow: bool,
    pub selectable: bool,
    pub override_translucent: bool,
    pub draw_effect_raw: u8,
    pub weapon_class: String,
}

impl CofLayer {
    /// Effective draw mode for this layer.
    #[inline]
    pub fn draw_effect(&self) -> CofDrawEffect {
        CofDrawEffect::from_flags(self.override_translucent, self.draw_effect_raw)
    }
}

/// Parsed classic Diablo II `.cof` composite animation definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cof {
    pub layer_count: usize,
    pub frames_per_direction: usize,
    pub directions: usize,
    pub box_min_x: i32,
    pub box_max_x: i32,
    pub box_min_y: i32,
    pub box_max_y: i32,
    /// Fixed-point animation speed (`256` = 25 fps).
    pub speed: i32,
    pub layers: Vec<CofLayer>,
    /// Per-frame animation event triggers (`frames_per_direction` entries).
    pub frame_triggers: Vec<u8>,
    /// Priority draw order flattened as `priority[(dir * frames_per_direction + frame) * layer_count + slot]`,
    /// where each entry is a component ID (`0..=15`).
    pub priority: Vec<u8>,
}

impl Cof {
    /// Parses a COF binary buffer.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < COF_HEADER_SIZE {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: COF_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        let layer_count = usize::from(bytes[0]);
        let frames_per_direction = usize::from(bytes[1]);
        let directions = usize::from(bytes[2]);
        let box_min_x = read_i32_le(bytes, 8)?;
        let box_max_x = read_i32_le(bytes, 12)?;
        let box_min_y = read_i32_le(bytes, 16)?;
        let box_max_y = read_i32_le(bytes, 20)?;
        let speed = read_i32_le(bytes, 24)?;

        let layers_bytes = layer_count * COF_LAYER_SIZE;
        let priority_bytes = directions
            .checked_mul(frames_per_direction)
            .and_then(|v| v.checked_mul(layer_count))
            .ok_or_else(|| LegacyError::InvalidHeader {
                format: "COF",
                detail: "priority table size overflow".into(),
            })?;
        let expected = COF_HEADER_SIZE + layers_bytes + frames_per_direction + priority_bytes;
        if bytes.len() < expected {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected,
                actual: bytes.len(),
            });
        }

        let mut layers = Vec::with_capacity(layer_count);
        for i in 0..layer_count {
            let off = COF_HEADER_SIZE + i * COF_LAYER_SIZE;
            let comp_raw = bytes[off];
            let component =
                Component::from_u8(comp_raw).ok_or_else(|| LegacyError::CorruptPayload {
                    format: "COF",
                    detail: format!("layer {i} has invalid component id {comp_raw}"),
                })?;
            let shadow = bytes[off + 1] != 0;
            let selectable = bytes[off + 2] != 0;
            let override_translucent = bytes[off + 3] != 0;
            let draw_effect_raw = bytes[off + 4];
            let wraw = &bytes[off + 5..off + 9];
            let end = wraw.iter().position(|&b| b == 0).unwrap_or(wraw.len());
            let weapon_class = String::from_utf8_lossy(&wraw[..end])
                .trim()
                .to_ascii_lowercase();
            layers.push(CofLayer {
                component,
                shadow,
                selectable,
                override_translucent,
                draw_effect_raw,
                weapon_class,
            });
        }

        let trig_start = COF_HEADER_SIZE + layers_bytes;
        let frame_triggers = bytes[trig_start..trig_start + frames_per_direction].to_vec();
        let prio_start = trig_start + frames_per_direction;
        let priority = bytes[prio_start..prio_start + priority_bytes].to_vec();

        Ok(Self {
            layer_count,
            frames_per_direction,
            directions,
            box_min_x,
            box_max_x,
            box_min_y,
            box_max_y,
            speed,
            layers,
            frame_triggers,
            priority,
        })
    }

    /// Animation playback rate in frames per second (`speed == 256` -> `25.0` fps).
    #[inline]
    pub fn fps(&self) -> f32 {
        25.0 * (self.speed.max(1) as f32) / 256.0
    }

    /// Returns the component draw order slice `[back .. front]` for `(direction, frame)`.
    pub fn priority_order(&self, direction: usize, frame: usize) -> Option<&[u8]> {
        if direction >= self.directions || frame >= self.frames_per_direction {
            return None;
        }
        let start = (direction * self.frames_per_direction + frame) * self.layer_count;
        self.priority.get(start..start + self.layer_count)
    }

    /// Finds the layer descriptor for `component`, if present in this COF.
    pub fn layer(&self, component: Component) -> Option<&CofLayer> {
        self.layers.iter().find(|l| l.component == component)
    }
}

/// Optional per-layer color shift binding (`palshift.dat` + table index).
#[derive(Clone, Debug)]
pub struct LayerPalShift {
    pub palshift: Arc<PalShift>,
    pub table_index: usize,
}

/// Resolved drawable layer reference produced by [`CompositeActor::ordered_layers`].
pub struct CompositeLayerDraw<'a> {
    pub component: Component,
    pub layer: &'a CofLayer,
    pub frame: &'a DccFrame,
    pub palshift: Option<&'a LayerPalShift>,
}

/// Multi-layer classic Diablo II hero / monster / NPC / object composite actor
/// combining a [`Cof`] with component [`Dcc`] sprites and optional per-layer [`PalShift`] tints.
#[derive(Clone, Debug)]
pub struct CompositeActor {
    pub cof: Arc<Cof>,
    components: [Option<Arc<Dcc>>; Component::COUNT],
    layer_shifts: [Option<LayerPalShift>; Component::COUNT],
    default_shift: Option<LayerPalShift>,
}

impl CompositeActor {
    /// Creates a composite actor from a decoded [`Cof`].
    pub fn new(cof: Arc<Cof>) -> Self {
        Self {
            cof,
            components: std::array::from_fn(|_| None),
            layer_shifts: std::array::from_fn(|_| None),
            default_shift: None,
        }
    }

    /// Attaches a decoded [`Dcc`] sprite to `component`.
    pub fn set_component(&mut self, component: Component, dcc: Arc<Dcc>) {
        self.components[component as usize] = Some(dcc);
    }

    /// Attaches a per-layer [`PalShift`] tint to `component`.
    pub fn set_layer_palshift(
        &mut self,
        component: Component,
        palshift: Arc<PalShift>,
        table_index: usize,
    ) {
        self.layer_shifts[component as usize] = Some(LayerPalShift {
            palshift,
            table_index,
        });
    }

    /// Sets a default [`PalShift`] tint applied to every layer without a per-layer override
    /// (e.g., monster/unique/champion color shift).
    pub fn set_default_palshift(&mut self, palshift: Arc<PalShift>, table_index: usize) {
        self.default_shift = Some(LayerPalShift {
            palshift,
            table_index,
        });
    }

    /// Returns the number of attached DCC component layers.
    pub fn attached_layer_count(&self) -> usize {
        self.components.iter().filter(|c| c.is_some()).count()
    }

    /// Loads a composite actor from installed D2R CASC files via [`LegacyAssetCache`].
    ///
    /// - `category`: `"chars"`, `"monsters"`, or `"objects"`
    /// - `token`: 2-character unit token (e.g. `"so"` Sorceress, `"fa"` Fallen)
    /// - `mode`: 2-character animation mode (e.g. `"tn"` town neutral, `"nu"` neutral, `"wl"` walk)
    /// - `weapon_class`: 3-character COF weapon class (e.g. `"stf"`, `"hth"`, `"1hs"`)
    /// - `equipment`: component armor/weapon codes (e.g. `[(Component::Hd, "lit"), (Component::Rh, "sst")]`);
    ///   layers absent from `equipment` default to `"lit"`.
    pub fn load_from_gamefiles(
        cache: &LegacyAssetCache,
        gamefiles: &GameFiles,
        category: &str,
        token: &str,
        mode: &str,
        weapon_class: &str,
        equipment: &[(Component, &str)],
        palshift_table: Option<usize>,
    ) -> Result<Self> {
        let cat = category.to_ascii_lowercase();
        let tok = token.to_ascii_lowercase();
        let md = mode.to_ascii_lowercase();
        let wc = weapon_class.to_ascii_lowercase();

        let cof_path = format!("data/global/{cat}/{tok}/cof/{tok}{md}{wc}.cof");
        let cof = cache.load_cof(gamefiles, &cof_path)?;
        let mut actor = Self::new(Arc::clone(&cof));

        for layer in &cof.layers {
            let equip = equipment
                .iter()
                .find(|(c, _)| *c == layer.component)
                .map(|(_, code)| code.to_ascii_lowercase())
                .unwrap_or_else(|| "lit".to_owned());
            if equip.is_empty() {
                continue;
            }
            let comp_code = layer.component.code();
            let layer_wc = if layer.weapon_class.is_empty() {
                wc.as_str()
            } else {
                layer.weapon_class.as_str()
            };
            let dcc_path = format!(
                "data/global/{cat}/{tok}/{comp_code}/{tok}{comp_code}{equip}{md}{layer_wc}.dcc"
            );
            if gamefiles.contains(&dcc_path) {
                let dcc = cache.load_dcc(gamefiles, &dcc_path)?;
                actor.set_component(layer.component, dcc);
            }
        }

        if let Some(table_index) = palshift_table {
            let ps_path = format!("data/global/{cat}/{tok}/cof/palshift.dat");
            if gamefiles.contains(&ps_path) {
                let ps = cache.load_palshift(gamefiles, &ps_path)?;
                actor.set_default_palshift(ps, table_index);
            }
        }

        Ok(actor)
    }

    /// Resolves all attached component frames in exact COF back-to-front priority order
    /// for `(direction, frame)`.
    pub fn ordered_layers(&self, direction: usize, frame: usize) -> Vec<CompositeLayerDraw<'_>> {
        if self.cof.directions == 0 || self.cof.frames_per_direction == 0 {
            return Vec::new();
        }
        let dir = direction % self.cof.directions;
        let frm = frame % self.cof.frames_per_direction;
        let Some(order) = self.cof.priority_order(dir, frm) else {
            return Vec::new();
        };

        let mut out = Vec::with_capacity(order.len());
        for &comp_id in order {
            let Some(comp) = Component::from_u8(comp_id) else {
                continue;
            };
            let Some(layer) = self.cof.layer(comp) else {
                continue;
            };
            let Some(dcc) = self.components[comp as usize].as_ref() else {
                continue;
            };
            if dcc.direction_count() == 0 || dcc.frames_per_direction == 0 {
                continue;
            }
            // Map COF direction onto DCC direction count when a component has fewer directions.
            let dcc_dir = (dir * dcc.direction_count()) / self.cof.directions;
            let dcc_frm = frm % (dcc.frames_per_direction as usize);
            let Some(dcc_frame) = dcc.frame(dcc_dir, dcc_frm) else {
                continue;
            };
            let palshift = self.layer_shifts[comp as usize]
                .as_ref()
                .or(self.default_shift.as_ref());
            out.push(CompositeLayerDraw {
                component: comp,
                layer,
                frame: dcc_frame,
                palshift,
            });
        }
        out
    }

    /// Computes the union pixel bounding box `[min_x, min_y, max_x, max_y]` relative to the actor's
    /// anchor `(0, 0)` across all attached layers for `(direction, frame)`.
    pub fn sprite_bounds(&self, direction: usize, frame: usize) -> Option<[i32; 4]> {
        let layers = self.ordered_layers(direction, frame);
        if layers.is_empty() {
            return None;
        }
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for l in layers {
            if l.frame.width == 0 || l.frame.height == 0 {
                continue;
            }
            min_x = min_x.min(l.frame.offset_x);
            min_y = min_y.min(l.frame.offset_y);
            max_x = max_x.max(l.frame.offset_x + l.frame.width as i32);
            max_y = max_y.max(l.frame.offset_y + l.frame.height as i32);
        }
        (min_x < max_x && min_y < max_y).then_some([min_x, min_y, max_x, max_y])
    }
}

/// Converts a world subtile delta `(dx, dy)` into Diablo II's 64-step clockwise compass direction
/// (`0 = South (+x, +y)`, `8 = SW`, `16 = W`, `24 = NW`, `32 = N`, `40 = NE`, `48 = E`, `56 = SE`).
#[inline]
pub fn delta_to_dir64(dx: f32, dy: f32) -> u8 {
    // Classic isometric screen vector: sx = dx - dy, sy = dx + dy (screen +Y is South).
    let sx = dx - dy;
    let sy = dx + dy;
    if sx * sx + sy * sy < 1e-6 {
        return 0;
    }
    // Angle clockwise from South (sx = 0, sy > 0): West is -sx (+90 deg), North is -sy (+180 deg), East is +sx (+270 deg).
    let angle = (-sx).atan2(sy);
    let turns = (angle / std::f32::consts::TAU).rem_euclid(1.0);
    ((turns * 64.0).round() as i32).rem_euclid(64) as u8
}

/// Maps a 64-step clockwise Diablo II compass direction (`0 = South`, clockwise) into the
/// interleaved direction index stored inside classic `.cof` / `.dcc` / `.dc6` sprite files.
#[inline]
pub fn classic_dir_to_dcc(dir64: u8, num_dirs: usize) -> usize {
    const D4: [usize; 4] = [0, 1, 2, 3]; // SW, NW, NE, SE
    const D8: [usize; 8] = [4, 0, 5, 1, 6, 2, 7, 3];
    const D16: [usize; 16] = [4, 8, 0, 9, 5, 10, 1, 11, 6, 12, 2, 13, 7, 14, 3, 15];
    const D32: [usize; 32] = [
        4, 16, 8, 17, 0, 18, 9, 19, 5, 20, 10, 21, 1, 22, 11, 23, 6, 24, 12, 25, 2, 26, 13, 27, 7,
        28, 14, 29, 3, 30, 15, 31,
    ];
    let d = usize::from(dir64 & 63);
    match num_dirs {
        0 | 1 => 0,
        4 => {
            // 4-dir sprites store [SW(8), NW(24), NE(40), SE(56)].
            let q = ((d + 64 - 8 + 8) & 63) >> 4;
            D4[q & 3]
        }
        8 => {
            let idx = ((d + 4) & 63) >> 3;
            D8[idx & 7]
        }
        16 => {
            let idx = ((d + 2) & 63) >> 2;
            D16[idx & 15]
        }
        32 => {
            let idx = ((d + 1) & 63) >> 1;
            D32[idx & 31]
        }
        n => ((d * n) / 64) % n,
    }
}
