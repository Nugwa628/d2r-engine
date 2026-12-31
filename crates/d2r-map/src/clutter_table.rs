//! grass_clutter: the original terrain-layer Clutter rows of the shared grass/clutter table CB11.
//!
//! STATED (public page `wiki/Technical/Clutter placement.md`): the game's biome loader turns each terrain layer's `Clutter` list into one
//! table entry per model and the frame job copies them into CB11, the same buffer that holds the
//! grass rows (row 2920 on). The original placement CS `clutter_placement_c` reads:
//! - rows `b*10 + l` (.x, uint): entry count of layer `l` of visible biome `b`;
//! - rows `40 + (b*240 + l*24 + k)*3 + {0,1,2}` for entry `k`:
//!   row0 = (type (uint), interval start, interval end, Scale.x),
//!   row1 = (Scale.y, Sink.x, Sink.y, RotationMax in radians),
//!   row2 = (model box size along model x, along model z, 0, 0);
//! - row 3520 component `b` (uint): the first type index of biome `b`.
//!
//! Interval rule (STATED): sum = the sum of the entry Densities; k = ClutterDensity / sum when
//! sum > ClutterDensity, else 1; entry i covers [start, start + Density_i * k) laid end to end
//! from 0. `IsFloorModel` is not read by the game.
//!
//! HOST: the type index of a model is its first-seen position over the biome's layers and entries
//! (the game's unique model list order was not traced; the order is not visible on screen).
use serde_json::Value;

pub mod frame;

pub type Result<T> = std::result::Result<T, String>;

/// CB11 bytes (the shared grass/clutter table, `map_grass_placement::CB_BYTES[2]`).
pub const CB11_BYTES: usize = 56336;
/// Row of the per-biome first type index.
pub const TYPE_BASE_ROW: usize = 3520;
/// First entry row.
pub const ENTRY_ROW: usize = 40;
/// Entries per layer the CS reads (unrolled loop) and per-biome unique types (game log string).
pub const MAX_ENTRIES: usize = 24;
pub const MAX_TYPES_PER_BIOME: usize = 24;
/// Unique types over all visible biomes (game log string, 0x27).
pub const MAX_TYPES: usize = 39;
/// Layers per biome in the table and visible biomes (CB11 row 3520 has 4 components).
pub const LAYERS_PER_BIOME: usize = 10;
pub const MAX_BIOMES: usize = 4;
/// Records per type: one per point of the 72 x 72 grid.
pub const RECORDS_PER_TYPE: u32 = 5184;
/// Grid points per side and spacing (HD units) of one 180-unit square.
pub const GRID: u32 = 72;
pub const SPACING: f32 = 2.5;

/// One entry as the game encodes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub model: String,
    /// Global type index (biome base + first-seen position in the biome).
    pub ty: u32,
    pub start: f32,
    pub end: f32,
    pub scale: [f32; 2],
    pub sink: [f32; 2],
    pub rotation_max: f32,
    pub extent: [f32; 2],
}

/// The encoded clutter of up to four biomes (`layers[i]`, biome `i / 10`, layer `i % 10`).
#[derive(Clone, Debug, PartialEq)]
pub struct ClutterTable {
    /// `layers[i]` = encoded entries of table layer `i`.
    pub layers: Vec<Vec<Entry>>,
    /// Model path of each global type.
    pub types: Vec<String>,
    /// First type of each biome (row 3520).
    pub base: [u32; MAX_BIOMES],
}

fn num(v: &Value, key: &str, axis: Option<&str>) -> Result<f32> {
    let x = match axis {
        None => v.get(key),
        Some(a) => v.get(key).and_then(|c| c.get(a)),
    };
    let x = x.and_then(Value::as_f64).ok_or_else(|| format!("clutter field {key}{}", axis.map(|a| format!(".{a}")).unwrap_or_default()))?;
    let f = x as f32;
    if !f.is_finite() {
        return Err(format!("nonfinite clutter field {key}"));
    }
    Ok(f)
}

impl ClutterTable {
    /// Encodes `layers` (the concatenated `terrainLayers` of the visible biomes, 10 per biome as in
    /// the grass rows). `extent(model)` = the model's bounding-box size along model x and z.
    pub fn new(layers: &Value, extent: &dyn Fn(&str) -> [f32; 2]) -> Result<Self> {
        let layers = layers.as_array().ok_or("biome layers array")?;
        if layers.len() > LAYERS_PER_BIOME * MAX_BIOMES {
            return Err("clutter layer capacity".into());
        }
        let mut out = Self { layers: vec![], types: vec![], base: [0; MAX_BIOMES] };
        let mut biome_types: Vec<String> = vec![];
        for (i, l) in layers.iter().enumerate() {
            if i % LAYERS_PER_BIOME == 0 {
                out.types.append(&mut biome_types);
                if out.types.len() > MAX_TYPES {
                    return Err(format!("{} clutter types exceed the game's {MAX_TYPES}", out.types.len()));
                }
                out.base[i / LAYERS_PER_BIOME] = out.types.len() as u32;
            }
            let list = match l.get("Clutter") {
                None => &[][..],
                Some(v) => v.as_array().ok_or("Clutter array")?.as_slice(),
            };
            if list.len() > MAX_ENTRIES {
                return Err(format!("layer {i}: {} clutter entries exceed {MAX_ENTRIES}", list.len()));
            }
            let densities = list.iter().map(|c| num(c, "Density", None)).collect::<Result<Vec<_>>>()?;
            let sum: f32 = densities.iter().sum();
            let cap = if list.is_empty() { 0.0 } else { num(l, "ClutterDensity", None)? };
            let k = if sum > cap { cap / sum } else { 1.0 };
            let mut start = 0.0f32;
            let mut entries = vec![];
            for (c, d) in list.iter().zip(densities) {
                let model = c.get("ModelFilename").and_then(Value::as_str).ok_or("clutter ModelFilename")?.to_string();
                let local = match biome_types.iter().position(|m| *m == model) {
                    Some(p) => p,
                    None => {
                        biome_types.push(model.clone());
                        biome_types.len() - 1
                    }
                };
                if biome_types.len() > MAX_TYPES_PER_BIOME {
                    return Err(format!("biome {}: clutter types exceed {MAX_TYPES_PER_BIOME}", i / LAYERS_PER_BIOME));
                }
                let end = d * k + start;
                entries.push(Entry {
                    ty: out.base[i / LAYERS_PER_BIOME] + local as u32,
                    start,
                    end,
                    scale: [num(c, "Scale", Some("x"))?, num(c, "Scale", Some("y"))?],
                    sink: [num(c, "Sink", Some("x"))?, num(c, "Sink", Some("y"))?],
                    rotation_max: num(c, "RotationMax", None)? * 0.017_453_292,
                    extent: extent(&model),
                    model,
                });
                start = end;
            }
            out.layers.push(entries);
        }
        out.types.append(&mut biome_types);
        if out.types.len() > MAX_TYPES {
            return Err(format!("{} clutter types exceed the game's {MAX_TYPES}", out.types.len()));
        }
        Ok(out)
    }

    /// Writes the clutter rows into `c11` (CB11, [`CB11_BYTES`]). Grass rows are not touched.
    pub fn write(&self, c11: &mut [u8]) -> Result<()> {
        if c11.len() != CB11_BYTES {
            return Err("CB11 extent".into());
        }
        let mut put = |row: usize, col: usize, bits: u32| {
            let at = (row * 4 + col) * 4;
            c11[at..at + 4].copy_from_slice(&bits.to_le_bytes());
        };
        for (i, entries) in self.layers.iter().enumerate() {
            let (b, l) = (i / LAYERS_PER_BIOME, i % LAYERS_PER_BIOME);
            put(b * LAYERS_PER_BIOME + l, 0, entries.len() as u32);
            for (k, e) in entries.iter().enumerate() {
                let r = ENTRY_ROW + (b * 240 + l * MAX_ENTRIES + k) * 3;
                // The CS adds the biome's first type (row 3520) to this column: the row holds the
                // type index inside the biome.
                for (col, bits) in [e.ty - self.base[b], e.start.to_bits(), e.end.to_bits(), e.scale[0].to_bits()].into_iter().enumerate() {
                    put(r, col, bits);
                }
                for (col, v) in [e.scale[1], e.sink[0], e.sink[1], e.rotation_max].into_iter().enumerate() {
                    put(r + 1, col, v.to_bits());
                }
                put(r + 2, 0, e.extent[0].to_bits());
                put(r + 2, 1, e.extent[1].to_bits());
            }
        }
        for (b, base) in self.base.iter().enumerate() {
            put(TYPE_BASE_ROW, b, *base);
        }
        Ok(())
    }

    /// Types that any entry can place (positive interval). Others never get a record.
    pub fn placed_types(&self) -> Vec<u32> {
        let mut t: Vec<u32> = self.layers.iter().flatten().filter(|e| e.end > e.start).map(|e| e.ty).collect();
        t.sort_unstable();
        t.dedup();
        t
    }
}

/// The game's hash `frac(sin(dot(v, (12.9898, 78.233))) * 43758.5469)` in f32 (CPU reference;
/// the GPU `sincos` differs in the last bits, so CPU and GPU records are not bit-equal).
pub fn hash(v: [f32; 2]) -> f32 {
    let d = v[0] * 12.9898 + v[1] * 78.233;
    let x = d.sin() * 43758.547;
    x - x.floor()
}

/// One placed record (u0 layout: x, y, z, rotation, then scale at byte 16).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub ty: u32,
    pub pos: [f32; 3],
    pub rotation: f32,
    pub scale: f32,
}

/// CPU reference of the original placement over one square at `origin` (CB10[47].zw) for a
/// flat terrain at `height` (the t41 value) with every cell unmasked, every point in view, and
/// `layer_at(q)` = (biome, layer) of the point. For tests and counts only.
pub fn place_cpu(t: &ClutterTable, origin: [f32; 2], height: f32, layer_at: &dyn Fn([f32; 2]) -> (usize, usize)) -> Vec<Record> {
    let mut out = vec![];
    for tz in 0..GRID {
        for tx in 0..GRID {
            let p = [tx as f32 * SPACING + origin[0], tz as f32 * SPACING + origin[1]];
            let angle = hash(p) * std::f32::consts::TAU;
            let radius = hash([p[1], p[0]]).sqrt();
            let q = [p[0] + radius * angle.cos() * SPACING, p[1] + radius * angle.sin() * SPACING];
            let y = 512.0 - 4096.0 * height;
            let (b, l) = layer_at(q);
            let Some(entries) = t.layers.get(b * LAYERS_PER_BIOME + l) else { continue };
            let m = |v: f32| if v * 100.0 >= -(v * 100.0) { 100.0 * (v * 0.01).fract() } else { -100.0 * (-v * 0.01).fract() };
            let r = hash([12.0 * m(q[0]), 12.0 * m(q[1])]);
            if let Some(e) = entries.iter().find(|e| e.start < r && r <= e.end) {
                let r2 = hash([12.0 * q[1], 12.0 * q[0]]);
                out.push(Record {
                    ty: e.ty,
                    pos: [q[0], y + e.sink[0] + r2 * (e.sink[1] - e.sink[0]), q[1]],
                    rotation: r2 * 2.0 * e.rotation_max - e.rotation_max,
                    scale: e.scale[0] + r2 * (e.scale[1] - e.scale[0]),
                });
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "clutter_table_tests.rs"]
mod tests;

/// The physical LOD0 file of a declared Clutter model (`x.model` -> `x_lod0.model`), the form the
/// game's model loader resolves (see `clutter_profile.rs`). HOST: LOD0 always (the game's Clutter
/// LOD choice is UNRESOLVED; region models use LOD0 too).
pub fn lod0_path(declared: &str) -> String {
    if let Some(selected) = crate::model_detail::selected(declared) { return selected; }
    match declared.strip_suffix(".model") {
        Some(stem) if !stem.ends_with("_lod0") => format!("{stem}_lod0.model"),
        _ => declared.to_string(),
    }
}

/// Box size along model x and z of an imported model's parts (the encoder's extents; HOST: from
/// the vertex positions, the game reads the model's stored bounds).
pub fn model_extent(m: &crate::generation::model_import::ImportedModel) -> [f32; 2] {
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for p in m.positions_xz() {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    if lo[0] > hi[0] { [0.0; 2] } else { [hi[0] - lo[0], hi[1] - lo[1]] }
}
