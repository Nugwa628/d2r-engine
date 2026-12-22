//! 908 step G: ground surface (BMGND) per piece.
//!
//! Port of the project's Python region-5 ground generator, including its
//! physics floor parser, scene transforms and terrain classification.
//! Input is an assembly manifest
//! (`assemble(...)` output, e.g. [`PieceRecord::assembly`]); output is the
//! triangle soup the Python wrote to `terrain/ground-surface.bin`:
//!
//! `b"BMGND152"`, u32 triangle count, u32 physics triangle count, then
//! `count x 3 vertices x xyz` little-endian f32.
//!
//! Order (as in Python): first every floor-tagged physics triangle in entity
//! order (first occurrence of each `(file, world)` pair, file triangle order),
//! then every TerrainMaterial triangle in placement order followed by
//! `roomGround` order (part order, source triangle order). Triangles whose XZ
//! projection has `|cross| <= 1e-7` are dropped in both groups.
//!
//! Original: `.physics` static triangle sections, `PhysicsBodyDefinitionComponent`
//! data (filter, bodytype, fixtures), model meshes, material techniques and the
//! HD transform chains in the assembly.
//! AUTHORED (from_window_sources host adapter rules, retained unchanged): the preset anchor
//! translation (`bank45/shore27/anchor-proof.json`, added to `preset` placements
//! only), flat `roomGround` fixtures, the floor-before-terrain ordering used by
//! the host's "highest floor, terrain fallback" lookup, the 1e-7 degenerate
//! filter, and the importer first-part rule (see [`model`]).
//! UNRESOLVED (as in Python): native floor selection/collision policy; scene
//! computes a normal matrix inverse per placement, which is not needed here and
//! is not reproduced (a singular placement matrix does not fail).
mod model;
mod physics;

pub use model::{ModelGround, TerrainPart};
pub use physics::PhysicsMesh;

use super::assembled::{AssembledPiece, Link, Offset};
use super::world::PieceRecord;
use d2r_assets::source::AssetSource;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const MAGIC: &[u8; 8] = b"BMGND152";

#[derive(Debug, Clone)]
pub struct GroundError(pub String);
impl std::fmt::Display for GroundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for GroundError {}
pub type Result<T> = std::result::Result<T, GroundError>;

/// Horizontal displacement per unit of height along the original unit ground
/// ray. Its two symmetric endpoints use offsets 612.37244 HD and 499.99994 HD.
pub const UNIT_GROUND_SHEAR: f64 = 612.37244_f32 as f64 / 499.99994_f32 as f64;
fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(GroundError(m.into()))
}

type Mat = [[f64; 4]; 4];

/// Immutable inputs and caches shared by every producer thread.
pub struct GroundShared {
    /// AUTHORED preset anchor (xyz), added to `preset` placements.
    pub anchor: [f64; 3],
    models: Mutex<HashMap<String, Arc<ModelGround>>>,
    floor_models: Mutex<HashMap<String, std::result::Result<Arc<ModelGround>, String>>>,
    physics: Mutex<HashMap<String, Arc<PhysicsMesh>>>,
}

impl GroundShared {
    pub fn new(anchor: [f64; 3]) -> Self {
        Self { anchor, models: Mutex::default(), floor_models: Mutex::default(), physics: Mutex::default() }
    }
    /// Anchor from `artifacts/developer-update43/bank45/shore27/anchor-proof.json`
    /// (`anchor[:3]`), the file both Python scripts read.
    pub fn load(repo: &std::path::Path) -> Result<Self> {
        // arrow GameFiles: the AUTHORED preset anchor constant, no repository proof file.
        if d2r_assets::gamefiles::active().is_some() {
            return Ok(Self::new(super::window_packets::PRESET_ANCHOR));
        }
        let p = repo.join("artifacts/developer-update43/bank45/shore27/anchor-proof.json");
        let bytes = std::fs::read(&p).map_err(|e| GroundError(format!("{}: {e}", p.display())))?;
        Self::from_anchor_json(&bytes)
    }
    pub fn from_anchor_json(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| GroundError(e.to_string()))?;
        let a = v["anchor"].as_array().filter(|a| a.len() >= 3).ok_or_else(|| GroundError("anchor".into()))?;
        let f = |i: usize| a[i].as_f64().ok_or_else(|| GroundError("anchor number".into()));
        Ok(Self::new([f(0)?, f(1)?, f(2)?]))
    }
    fn model(&self, name: &str, source: &mut dyn AssetSource) -> Result<Arc<ModelGround>> {
        if let Some(m) = self.models.lock().unwrap().get(name) {
            return Ok(m.clone());
        }
        let a = source.read(name).map_err(|e| GroundError(format!("{name}: {e}")))?;
        let m = Arc::new(model::read(a.bytes()).map_err(|e| GroundError(format!("{name}: {e}")))?);
        Ok(self.models.lock().unwrap().entry(name.to_string()).or_insert(m).clone())
    }
    fn floor_model(&self, name: &str, source: &mut dyn AssetSource) -> Result<Arc<ModelGround>> {
        if let Some(cached) = self.floor_models.lock().unwrap().get(name) {
            return cached.clone().map_err(GroundError);
        }
        let res = source
            .read(name)
            .map_err(|e| format!("{name}: {e}"))
            .and_then(|a| model::read_floor_model(a.bytes()).map(Arc::new).map_err(|e| format!("{name}: {e}")));
        self.floor_models.lock().unwrap().entry(name.to_string()).or_insert(res).clone().map_err(GroundError)
    }
    fn physics(&self, name: &str, source: &mut dyn AssetSource) -> Result<Arc<PhysicsMesh>> {
        if let Some(m) = self.physics.lock().unwrap().get(name) {
            return Ok(m.clone());
        }
        let a = source.read(name).map_err(|e| GroundError(format!("{name}: {e}")))?;
        let m = Arc::new(physics::parse(a.bytes()).map_err(|e| GroundError(format!("{name}: {e}")))?);
        Ok(self.physics.lock().unwrap().entry(name.to_string()).or_insert(m).clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptKind {
    Physics,
    Terrain,
    RoomGround,
    FloorModel,
}

/// Contiguous triangle range contributed by one source instance.
#[derive(Debug, Clone)]
pub struct GroundReceipt {
    pub kind: ReceiptKind,
    pub source: String,
    /// Entity index (physics), placement index (terrain) or roomGround index.
    pub record: usize,
    /// Assembly provenance: entity/placement `placement`, or roomGround `cell`.
    pub provenance: Value,
    pub first: usize,
    pub count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct GroundSurface {
    pub triangles: Vec<[[f32; 3]; 3]>,
    pub physics_triangles: usize,
    pub receipts: Vec<GroundReceipt>,
    /// Floor fixtures the Python reader rejects (non-static, non-file shape, bone-bound).
    pub unsupported_fixtures: usize,
}

impl GroundSurface {
    /// BMGND bytes in the original Python ground generator's output order.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.triangles.len() * 36);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.triangles.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.physics_triangles as u32).to_le_bytes());
        for t in &self.triangles {
            for v in t {
                for x in v {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
        out
    }
}

/// Parse BMGND bytes into (triangles, physics triangle count).
pub fn parse_bytes(raw: &[u8]) -> Result<(Vec<[[f32; 3]; 3]>, usize)> {
    if raw.len() < 16 || &raw[..8] != MAGIC {
        return err("not BMGND");
    }
    let n = u32::from_le_bytes(raw[8..12].try_into().unwrap()) as usize;
    let p = u32::from_le_bytes(raw[12..16].try_into().unwrap()) as usize;
    if raw.len() != 16 + n * 36 || p > n {
        return err("BMGND length");
    }
    let f = |at: usize| f32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
    let tris = (0..n)
        .map(|i| std::array::from_fn(|v| std::array::from_fn(|k| f(16 + i * 36 + v * 12 + k * 4))))
        .collect();
    Ok((tris, p))
}

/// scene `world`: product of the reversed transform chain, `+ offsetWorld`,
/// `+ anchor` for preset placements.
fn chain_world(chain: &[Link], offset: &Offset, preset: bool, anchor: &[f64; 3]) -> Result<Mat> {
    let mut w = crate::terrain::chain_world(chain).map_err(|e| GroundError(format!("transform: {e}")))?;
    let off = offset.f64s().ok_or_else(|| GroundError("three vector".into()))?;
    for k in 0..3 {
        w[3][k] += off[k];
    }
    if preset {
        for k in 0..3 {
            w[3][k] += anchor[k];
        }
    }
    Ok(w)
}

/// Exact planar world transform used by an authored static floor fixture.
pub fn planar_fixture_transform(entity: &super::assembled::Entity, anchor: [f64; 3]) -> Result<[[f64; 4]; 4]> {
    chain_world(&entity.row.chain, &entity.offset, entity.placement.is_preset(), &anchor)
}

fn vec3(v: &Value) -> Result<[f64; 3]> {
    let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(|| GroundError("three vector".into()))?;
    let f = |i: usize| a[i].as_f64().ok_or_else(|| GroundError("vector number".into()));
    Ok([f(0)?, f(1)?, f(2)?])
}

/// numpy `p @ world[:3,:3] + world[3,:3]` in float64.
#[inline]
fn apply(p: [f32; 3], m: &Mat) -> [f64; 3] {
    let p = [p[0] as f64, p[1] as f64, p[2] as f64];
    let mut q = [0.0f64; 3];
    for (j, out) in q.iter_mut().enumerate() {
        let mut s = 0.0;
        for k in 0..3 {
            s += p[k] * m[k][j];
        }
        *out = s + m[3][j];
    }
    q
}

/// Append the non-degenerate triangles (XZ cross > 1e-7, float64) as f32.
fn emit(out: &mut Vec<[[f32; 3]; 3]>, verts: &[[f64; 3]], tris: impl Iterator<Item = [u32; 3]>) -> Result<usize> {
    let before = out.len();
    for t in tris {
        let [a, b, c] = t.map(|i| verts.get(i as usize).copied());
        let (Some(a), Some(b), Some(c)) = (a, b, c) else { return err("triangle index out of range") };
        let (ux, uz) = (b[0] - a[0], b[2] - a[2]);
        let (vx, vz) = (c[0] - a[0], c[2] - a[2]);
        if (ux * vz - uz * vx).abs() > 1e-7 {
            out.push([a, b, c].map(|v| v.map(|x| x as f32)));
        }
    }
    Ok(out.len() - before)
}

/// Ground surface of a JSON assembly manifest (one piece or a whole region):
/// [`ground_piece`] of its consumer view.
pub fn ground_surface(assembly: &Value, shared: &GroundShared, source: &mut dyn AssetSource) -> Result<GroundSurface> {
    ground_piece(&AssembledPiece::from_json(assembly).map_err(GroundError)?, shared, source)
}

/// Ground surface of a typed assembly (one piece or a whole region).
/// Deterministic; callable concurrently with one `source` per thread.
pub fn ground_piece(assembly: &AssembledPiece, shared: &GroundShared, source: &mut dyn AssetSource) -> Result<GroundSurface> {
    let mut s = floor_physics(assembly, shared, source, 0.0)?;
    let mut verts = Vec::new();
    // --- scene.scene terrain surfaces (placements, then roomGround) ---
    for (pi, p) in assembly.placements.iter().enumerate() {
        let name = &*p.row.resolved_model;
        let mask = p.row.visible_layers().ok_or_else(|| GroundError("visibleLayers".into()))?;
        let model = shared.model(name, source)?;
        if model.parts.is_empty() {
            continue;
        }
        let world = chain_world(&p.row.chain, &p.offset, p.placement.is_preset(), &shared.anchor)?;
        terrain_parts(&mut s, &model, &world, mask, ReceiptKind::Terrain, name, pi, p.placement.value.clone(), &mut verts)?;
    }
    for (ri, g) in assembly.room_ground.iter().enumerate() {
        let name = g["model"].as_str().ok_or_else(|| GroundError("roomGround model".into()))?;
        let scale = vec3(&g["scale"])?;
        let off = vec3(&g["offsetWorld"])?;
        let mut world = crate::terrain::identity();
        for k in 0..3 {
            world[k][k] = scale[k];
            world[3][k] = off[k];
        }
        let model = shared.model(name, source)?;
        terrain_parts(&mut s, &model, &world, u32::MAX as u64, ReceiptKind::RoomGround, name, ri, g["cell"].clone(), &mut verts)?;
    }
    Ok(s)
}

/// Static floor fixtures in the planar coordinates used by unit paths. Keep
/// faces parallel to the world Y axis when the oblique ground ray can hit them.
pub fn unit_floor_physics(assembly: &AssembledPiece, shared: &GroundShared, source: &mut dyn AssetSource) -> Result<GroundSurface> {
    floor_physics(assembly, shared, source, UNIT_GROUND_SHEAR)
}

/// The static floor fixtures alone, unsheared (the physics prefix of [`ground_piece`]), for hosts
/// that sample their floor at planar x/z (the world host's bridge decks).
pub fn planar_floor_physics(assembly: &AssembledPiece, shared: &GroundShared, source: &mut dyn AssetSource) -> Result<GroundSurface> {
    floor_physics(assembly, shared, source, 0.0)
}

fn floor_physics(assembly: &AssembledPiece, shared: &GroundShared, source: &mut dyn AssetSource, shear: f64) -> Result<GroundSurface> {
    let mut s = GroundSurface::default();
    // --- physics_floor.prepare ---
    let mut seen: HashSet<(String, [u64; 16])> = HashSet::new();
    let mut entries: Vec<(String, Mat, usize)> = Vec::new();
    let empty = Vec::new();
    for (ei, e) in assembly.entities.iter().enumerate() {
        for body in e.row.components.iter() {
            if body["type"] != "PhysicsBodyDefinitionComponent" || body["filter"] != "floor" {
                continue;
            }
            for fixture in body["fixturedefs"].as_array().unwrap_or(&empty) {
                let shape = &fixture["shapetype"];
                let bone = fixture.get("boneindex").map_or(Some(-1), Value::as_i64);
                if body["bodytype"] != "static" || shape["type"] != "PhysicsFileDefinition" || bone != Some(-1) {
                    s.unsupported_fixtures += 1;
                    continue;
                }
                let name = shape["filename"].as_str().ok_or_else(|| GroundError("physics filename".into()))?.to_lowercase();
                let world = chain_world(&e.row.chain, &e.offset, e.placement.is_preset(), &shared.anchor)?;
                let mut bits = [0u64; 16];
                for (i, b) in bits.iter_mut().enumerate() {
                    *b = world[i / 4][i % 4].to_bits();
                }
                if seen.insert((name.clone(), bits)) {
                    entries.push((name, world, ei));
                }
            }
        }
    }
    let mut verts = Vec::new();
    for (name, world, ei) in &entries {
        let mesh = shared.physics(name, source)?;
        verts.clear();
        verts.extend(mesh.vertices.iter().map(|p| {
            let [x, y, z] = apply(*p, world);
            if shear == 0.0 { [x, y, z] } else { [x - shear * y, y, z - shear * y] }
        }));
        let first = s.triangles.len();
        let count = emit(&mut s.triangles, &verts, mesh.triangles.iter().copied())?;
        s.receipts.push(GroundReceipt {
            kind: ReceiptKind::Physics,
            source: name.clone(),
            record: *ei,
            provenance: assembly.entities[*ei].placement.value.clone(),
            first,
            count,
        });
    }
    s.physics_triangles = s.triangles.len();
    Ok(s)
}

#[allow(clippy::too_many_arguments)]
fn terrain_parts(
    s: &mut GroundSurface,
    model: &ModelGround,
    world: &Mat,
    mask: u64,
    kind: ReceiptKind,
    name: &str,
    record: usize,
    provenance: Value,
    verts: &mut Vec<[f64; 3]>,
) -> Result<()> {
    for part in &model.parts {
        if mask & part.render_layer as u64 == 0 {
            continue;
        }
        verts.clear();
        verts.extend(part.positions.iter().map(|p| apply(*p, world)));
        let first = s.triangles.len();
        let tris = part.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]);
        let count = emit(&mut s.triangles, verts, tris)?;
        s.receipts.push(GroundReceipt {
            kind,
            source: name.to_string(),
            record,
            provenance: provenance.clone(),
            first,
            count,
        });
    }
    Ok(())
}

/// Ground surface of one produced piece (its region-coordinate assembly).
pub fn piece_ground(rec: &PieceRecord, shared: &GroundShared, source: &mut dyn AssetSource) -> Result<GroundSurface> {
    let a = rec.assembly.as_ref().ok_or_else(|| GroundError(format!("piece {}: no assembly", rec.index)))?;
    ground_piece(a, shared, source)
}

struct XzTri {
    ax: f64,
    az: f64,
    bx: f64,
    bz: f64,
    cx: f64,
    cz: f64,
    inv_det: f64,
    min_x: f64,
    max_x: f64,
    min_z: f64,
    max_z: f64,
}

impl XzTri {
    const BARY_EPS: f64 = 1e-5;

    fn contains(&self, x: f64, z: f64) -> bool {
        if x < self.min_x || x > self.max_x || z < self.min_z || z > self.max_z {
            return false;
        }
        let w0 = ((self.bx - self.ax) * (z - self.az) - (self.bz - self.az) * (x - self.ax)) * self.inv_det;
        if w0 < -Self::BARY_EPS {
            return false;
        }
        let w1 = ((self.cx - self.bx) * (z - self.bz) - (self.cz - self.bz) * (x - self.bx)) * self.inv_det;
        if w1 < -Self::BARY_EPS {
            return false;
        }
        1.0 - w0 - w1 >= -Self::BARY_EPS
    }
}

struct XzCoverage {
    tris: Vec<XzTri>,
    min_x: f64,
    min_z: f64,
    max_x: f64,
    max_z: f64,
    cell_size: f64,
    nx: usize,
    nz: usize,
    offsets: Vec<u32>,
    indices: Vec<u32>,
    huge: Vec<u32>,
}

impl XzCoverage {
    const CELL_SIZE: f64 = 4.0;
    const MIN_AREA_XZ: f64 = 1e-10;
    const MAX_CELLS_PER_TRI: usize = 1024;
    const MAX_GRID_DIM: usize = 4096;
    const MAX_GRID_CELLS: usize = 1_048_576;

    fn new(floor_physics: &[[[f32; 3]; 3]]) -> Self {
        let mut tris = Vec::with_capacity(floor_physics.len());
        let mut grid_tris: Vec<u32> = Vec::with_capacity(floor_physics.len());
        let mut huge: Vec<u32> = Vec::new();
        let mut min_x = f64::INFINITY;
        let mut min_z = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_z = f64::NEG_INFINITY;

        for [a, b, c] in floor_physics {
            let (ax, az) = (a[0] as f64, a[2] as f64);
            let (bx, bz) = (b[0] as f64, b[2] as f64);
            let (cx, cz) = (c[0] as f64, c[2] as f64);
            if ![ax, az, bx, bz, cx, cz].iter().all(|v| v.is_finite()) {
                continue;
            }
            let det = (bx - ax) * (cz - az) - (bz - az) * (cx - ax);
            if !det.is_finite() || 0.5 * det.abs() <= Self::MIN_AREA_XZ {
                continue;
            }
            let tmin_x = ax.min(bx).min(cx);
            let tmax_x = ax.max(bx).max(cx);
            let tmin_z = az.min(bz).min(cz);
            let tmax_z = az.max(bz).max(cz);
            let pad_x = (tmax_x - tmin_x) * (2.0 * XzTri::BARY_EPS) + 1e-6;
            let pad_z = (tmax_z - tmin_z) * (2.0 * XzTri::BARY_EPS) + 1e-6;
            let tri = XzTri {
                ax,
                az,
                bx,
                bz,
                cx,
                cz,
                inv_det: 1.0 / det,
                min_x: tmin_x - pad_x,
                max_x: tmax_x + pad_x,
                min_z: tmin_z - pad_z,
                max_z: tmax_z + pad_z,
            };
            let Ok(idx) = u32::try_from(tris.len()) else { break };
            let est_x = ((tri.max_x - tri.min_x) / Self::CELL_SIZE).ceil() + 1.0;
            let est_z = ((tri.max_z - tri.min_z) / Self::CELL_SIZE).ceil() + 1.0;
            let is_huge = !est_x.is_finite()
                || !est_z.is_finite()
                || est_x * est_z > Self::MAX_CELLS_PER_TRI as f64;
            if is_huge {
                huge.push(idx);
            } else {
                min_x = min_x.min(tri.min_x);
                max_x = max_x.max(tri.max_x);
                min_z = min_z.min(tri.min_z);
                max_z = max_z.max(tri.max_z);
                grid_tris.push(idx);
            }
            tris.push(tri);
        }

        let span_x = (max_x - min_x).max(0.0);
        let span_z = (max_z - min_z).max(0.0);
        if grid_tris.is_empty() || !span_x.is_finite() || !span_z.is_finite() {
            huge.extend(grid_tris);
            return Self {
                tris,
                min_x: 0.0,
                min_z: 0.0,
                max_x: 0.0,
                max_z: 0.0,
                cell_size: Self::CELL_SIZE,
                nx: 0,
                nz: 0,
                offsets: Vec::new(),
                indices: Vec::new(),
                huge,
            };
        }

        let mut cell_size = Self::CELL_SIZE;
        let max_span = span_x.max(span_z);
        if max_span > cell_size * Self::MAX_GRID_DIM as f64 {
            cell_size = max_span / Self::MAX_GRID_DIM as f64;
        }
        let area_cells = (span_x / cell_size).ceil().max(1.0) * (span_z / cell_size).ceil().max(1.0);
        if area_cells > Self::MAX_GRID_CELLS as f64 {
            cell_size *= (area_cells / Self::MAX_GRID_CELLS as f64).sqrt();
        }
        let nx = ((span_x / cell_size).ceil() as usize).clamp(1, Self::MAX_GRID_DIM);
        let nz = ((span_z / cell_size).ceil() as usize).clamp(1, Self::MAX_GRID_DIM);
        let grid_len = nx * nz;
        let cx_of = |x: f64| (((x - min_x) / cell_size).floor().max(0.0) as usize).min(nx - 1);
        let cz_of = |z: f64| (((z - min_z) / cell_size).floor().max(0.0) as usize).min(nz - 1);

        let mut offsets = vec![0u32; grid_len + 1];
        grid_tris.retain(|&ti| {
            let tri = &tris[ti as usize];
            let x0 = cx_of(tri.min_x);
            let x1 = cx_of(tri.max_x);
            let z0 = cz_of(tri.min_z);
            let z1 = cz_of(tri.max_z);
            let span = (x1 - x0 + 1).saturating_mul(z1 - z0 + 1);
            if span > Self::MAX_CELLS_PER_TRI {
                huge.push(ti);
                return false;
            }
            for cz in z0..=z1 {
                let row = cz * nx;
                for cx in x0..=x1 {
                    offsets[row + cx + 1] += 1;
                }
            }
            true
        });
        for i in 1..=grid_len {
            offsets[i] += offsets[i - 1];
        }
        let total = offsets[grid_len] as usize;
        let mut cursor = offsets[..grid_len].to_vec();
        let mut indices = vec![0u32; total];
        for &ti in &grid_tris {
            let tri = &tris[ti as usize];
            let x0 = cx_of(tri.min_x);
            let x1 = cx_of(tri.max_x);
            let z0 = cz_of(tri.min_z);
            let z1 = cz_of(tri.max_z);
            for cz in z0..=z1 {
                let row = cz * nx;
                for cx in x0..=x1 {
                    let cell = row + cx;
                    let slot = cursor[cell] as usize;
                    indices[slot] = ti;
                    cursor[cell] += 1;
                }
            }
        }

        Self { tris, min_x, min_z, max_x, max_z, cell_size, nx, nz, offsets, indices, huge }
    }

    fn covers_xz(&self, x: f64, z: f64) -> bool {
        if !x.is_finite() || !z.is_finite() {
            return false;
        }
        if self.nx > 0
            && self.nz > 0
            && x >= self.min_x
            && x <= self.max_x
            && z >= self.min_z
            && z <= self.max_z
        {
            let cx = (((x - self.min_x) / self.cell_size).floor().max(0.0) as usize).min(self.nx - 1);
            let cz = (((z - self.min_z) / self.cell_size).floor().max(0.0) as usize).min(self.nz - 1);
            let cell = cz * self.nx + cx;
            let start = self.offsets[cell] as usize;
            let end = self.offsets[cell + 1] as usize;
            if self.indices[start..end].iter().any(|&i| self.tris[i as usize].contains(x, z)) {
                return true;
            }
        }
        self.huge.iter().any(|&i| self.tris[i as usize].contains(x, z))
    }
}

fn has_static_floor_physics(components: &[Value]) -> bool {
    components.iter().any(|body| {
        body["type"] == "PhysicsBodyDefinitionComponent"
            && body["filter"] == "floor"
            && body["bodytype"] == "static"
            && body["fixturedefs"].as_array().is_some_and(|fixtures| {
                fixtures.iter().any(|fixture| {
                    let bone = fixture.get("boneindex").map_or(Some(-1), Value::as_i64);
                    fixture["shapetype"]["type"] == "PhysicsFileDefinition" && bone == Some(-1)
                })
            })
    })
}

fn is_walkable_floor_triangle(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> bool {
    let (ux, uy, uz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
    let (vx, vy, vz) = (c[0] - a[0], c[1] - a[1], c[2] - a[2]);
    let nx = uy * vz - uz * vy;
    let ny = uz * vx - ux * vz;
    let nz = ux * vy - uy * vx;
    let len2 = nx * nx + ny * ny + nz * nz;
    len2.is_finite() && len2 > 1e-14 && ny.abs() > 1e-7 && ny * ny >= 0.25 * len2
}

fn should_keep_floor_model_triangle(a: [f64; 3], b: [f64; 3], c: [f64; 3], coverage: Option<&XzCoverage>) -> bool {
    if !is_walkable_floor_triangle(a, b, c) {
        return false;
    }
    let Some(cov) = coverage else { return true };
    let cx = (a[0] + b[0] + c[0]) / 3.0;
    let cz = (a[2] + b[2] + c[2]) / 3.0;
    if !cov.covers_xz(a[0], a[2])
        || !cov.covers_xz(b[0], b[2])
        || !cov.covers_xz(c[0], c[2])
        || !cov.covers_xz(cx, cz)
        || !cov.covers_xz(0.5 * (a[0] + b[0]), 0.5 * (a[2] + b[2]))
        || !cov.covers_xz(0.5 * (b[0] + c[0]), 0.5 * (b[2] + c[2]))
        || !cov.covers_xz(0.5 * (c[0] + a[0]), 0.5 * (c[2] + a[2]))
    {
        return true;
    }
    let e_ab2 = (b[0] - a[0]).powi(2) + (b[2] - a[2]).powi(2);
    let e_bc2 = (c[0] - b[0]).powi(2) + (c[2] - b[2]).powi(2);
    let e_ca2 = (a[0] - c[0]).powi(2) + (a[2] - c[2]).powi(2);
    let max_edge2 = e_ab2.max(e_bc2).max(e_ca2);
    if max_edge2 <= 64.0 {
        return false;
    }
    let n = ((max_edge2.sqrt() / 4.0).ceil() as usize).clamp(3, 16);
    let inv_n = 1.0 / n as f64;
    for i in 0..=n {
        for j in 0..=(n - i) {
            let k = n - i - j;
            if i == n || j == n || k == n {
                continue;
            }
            let (u, v, w) = (i as f64 * inv_n, j as f64 * inv_n, k as f64 * inv_n);
            let x = u * a[0] + v * b[0] + w * c[0];
            let z = u * a[2] + v * b[2] + w * c[2];
            if !cov.covers_xz(x, z) {
                return true;
            }
        }
    }
    false
}

/// Gap-filtered walkable triangles from `floorModel: true` placements not already covered by static floor physics.
pub fn planar_floor_model_gaps(
    assembly: &AssembledPiece,
    shared: &GroundShared,
    source: &mut dyn AssetSource,
    floor_physics: Option<&GroundSurface>,
) -> Result<GroundSurface> {
    let mut s = GroundSurface::default();
    let coverage = floor_physics.filter(|surf| !surf.triangles.is_empty()).map(|surf| XzCoverage::new(&surf.triangles));
    let mut seen: HashSet<(String, [u64; 16], u64)> = HashSet::new();
    let mut verts = Vec::new();
    for (pi, p) in assembly.placements.iter().enumerate() {
        if p.row.model["floorModel"].as_bool() != Some(true) || has_static_floor_physics(&p.row.components) {
            continue;
        }
        let mask = p.row.visible_layers().unwrap_or(u32::MAX as u64);
        if mask == 0 {
            continue;
        }
        let name = p.row.resolved_model.to_ascii_lowercase();
        let world = chain_world(&p.row.chain, &p.offset, p.placement.is_preset(), &shared.anchor)?;
        let mut bits = [0u64; 16];
        for (i, b) in bits.iter_mut().enumerate() {
            *b = world[i / 4][i % 4].to_bits();
        }
        if !seen.insert((name.clone(), bits, mask)) {
            continue;
        }
        let Ok(model) = shared.floor_model(&name, source) else {
            s.unsupported_fixtures += 1;
            continue;
        };
        if model.parts.is_empty() {
            continue;
        }
        for part in &model.parts {
            if mask & part.render_layer as u64 == 0 {
                continue;
            }
            verts.clear();
            verts.extend(part.positions.iter().map(|pt| apply(*pt, &world)));
            let first = s.triangles.len();
            for tri in part.indices.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| verts.get(i as usize).copied());
                let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                    return err("triangle index out of range");
                };
                if should_keep_floor_model_triangle(a, b, c, coverage.as_ref()) {
                    s.triangles.push([a, b, c].map(|v| v.map(|x| x as f32)));
                }
            }
            let count = s.triangles.len() - first;
            if count > 0 {
                s.receipts.push(GroundReceipt {
                    kind: ReceiptKind::FloorModel,
                    source: name.clone(),
                    record: pi,
                    provenance: p.placement.value.clone(),
                    first,
                    count,
                });
            }
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn rect_tris(x0: f32, z0: f32, x1: f32, z1: f32, y: f32) -> [[[f32; 3]; 3]; 2] {
        [
            [[x0, y, z0], [x1, y, z0], [x1, y, z1]],
            [[x0, y, z0], [x1, y, z1], [x0, y, z1]],
        ]
    }

    #[test]
    fn xz_coverage_inside_edge_hole_and_outside() {
        let mut tris = Vec::new();
        // 12x12 ring around a 4x4 interior cutout hole at [4, 8] x [4, 8].
        tris.extend_from_slice(&rect_tris(0.0, 0.0, 12.0, 4.0, 0.0));
        tris.extend_from_slice(&rect_tris(0.0, 8.0, 12.0, 12.0, 0.0));
        tris.extend_from_slice(&rect_tris(0.0, 4.0, 4.0, 8.0, 0.0));
        tris.extend_from_slice(&rect_tris(8.0, 4.0, 12.0, 8.0, 0.0));
        // Degenerate zero-area triangle must be safely ignored.
        tris.push([[5.0, 0.0, 5.0], [6.0, 0.0, 5.0], [7.0, 0.0, 5.0]]);
        let cov = XzCoverage::new(&tris);

        assert!(cov.covers_xz(2.0, 2.0));
        // Shared diagonal edge between the two triangles of [0, 12] x [0, 4].
        assert!(cov.covers_xz(6.0, 2.0));
        // Shared boundary edge between bottom strip and left strip right on cell line z = 4.0.
        assert!(cov.covers_xz(2.0, 4.0));
        // Interior cutout hole must report uncovered.
        assert!(!cov.covers_xz(6.0, 6.0));
        assert!(!cov.covers_xz(4.5, 7.5));
        // Outside outer bounds must report uncovered.
        assert!(!cov.covers_xz(-0.5, 2.0));
        assert!(!cov.covers_xz(12.5, 6.0));
    }

    #[test]
    fn xz_coverage_handles_huge_triangle() {
        let huge = [[[-5000.0, 0.0, -5000.0], [5000.0, 0.0, -5000.0], [0.0, 0.0, 5000.0]]];
        let cov = XzCoverage::new(&huge);
        assert_eq!(cov.huge.len(), 1);
        assert!(cov.covers_xz(0.0, 0.0));
        assert!(!cov.covers_xz(4900.0, 4900.0));

        let mut far = Vec::new();
        far.extend_from_slice(&rect_tris(0.0, 0.0, 4.0, 4.0, 0.0));
        far.extend_from_slice(&rect_tris(50_000.0, 50_000.0, 50_004.0, 50_004.0, 0.0));
        let far_cov = XzCoverage::new(&far);
        assert!(far_cov.nx <= XzCoverage::MAX_GRID_DIM && far_cov.nz <= XzCoverage::MAX_GRID_DIM);
        assert!(far_cov.nx * far_cov.nz <= XzCoverage::MAX_GRID_CELLS);
        assert!(far_cov.covers_xz(2.0, 2.0));
        assert!(far_cov.covers_xz(50_002.0, 50_002.0));
        assert!(!far_cov.covers_xz(25_000.0, 25_000.0));
    }

    #[test]
    fn walkable_slope_filter_thresholds() {
        let tri_with_slope_deg = |deg: f64| {
            let rise = deg.to_radians().tan();
            ([0.0, 0.0, 0.0], [1.0, rise, 0.0], [0.0, 0.0, 1.0])
        };
        let (a, b, c) = tri_with_slope_deg(0.0);
        assert!(is_walkable_floor_triangle(a, b, c));
        let (a, b, c) = tri_with_slope_deg(45.0);
        assert!(is_walkable_floor_triangle(a, b, c));
        let (a, b, c) = tri_with_slope_deg(59.0);
        assert!(is_walkable_floor_triangle(a, b, c));
        let (a, b, c) = tri_with_slope_deg(61.0);
        assert!(!is_walkable_floor_triangle(a, b, c));
        assert!(!is_walkable_floor_triangle([0.0, 0.0, 0.0], [0.0, 4.0, 0.0], [0.0, 0.0, 4.0]));
        assert!(!is_walkable_floor_triangle([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]));
    }

    #[test]
    fn gap_filter_and_seam_lip_policy() {
        let phys = rect_tris(0.0, 0.0, 10.0, 10.0, 0.0);
        let cov = XzCoverage::new(&phys);

        assert!(!should_keep_floor_model_triangle([1.0, 0.1, 1.0], [5.0, 0.1, 1.0], [1.0, 0.1, 5.0], Some(&cov)));
        assert!(should_keep_floor_model_triangle([12.0, 0.1, 12.0], [14.0, 0.1, 12.0], [12.0, 0.1, 14.0], Some(&cov)));
        assert!(should_keep_floor_model_triangle([9.0, 0.1, 5.0], [12.0, 0.1, 4.0], [12.0, 0.1, 6.0], Some(&cov)));
        assert!(should_keep_floor_model_triangle([1.0, 0.1, 1.0], [5.0, 0.1, 1.0], [1.0, 0.1, 5.0], None));
        assert!(!should_keep_floor_model_triangle([0.0, 0.0, 0.0], [0.0, 5.0, 0.0], [0.0, 0.0, 5.0], None));
    }

    #[test]
    fn large_floor_quad_over_cutout_hole_is_kept() {
        let ring = |hx0: f32, hz0: f32, hx1: f32, hz1: f32| {
            let mut tris = Vec::new();
            tris.extend_from_slice(&rect_tris(0.0, 0.0, 30.0, hz0, 0.0));
            tris.extend_from_slice(&rect_tris(0.0, hz1, 30.0, 30.0, 0.0));
            tris.extend_from_slice(&rect_tris(0.0, hz0, hx0, hz1, 0.0));
            tris.extend_from_slice(&rect_tris(hx1, hz0, 30.0, hz1, 0.0));
            XzCoverage::new(&tris)
        };
        let t0 = ([0.0, 0.1, 0.0], [30.0, 0.1, 0.0], [30.0, 0.1, 30.0]);
        let t1 = ([0.0, 0.1, 0.0], [30.0, 0.1, 30.0], [0.0, 0.1, 30.0]);

        let centered_hole = ring(12.0, 12.0, 18.0, 18.0);
        assert!(should_keep_floor_model_triangle(t0.0, t0.1, t0.2, Some(&centered_hole)));
        assert!(should_keep_floor_model_triangle(t1.0, t1.1, t1.2, Some(&centered_hole)));

        // Off-diagonal cutout where corners, centroid (20, 10) and edge midpoints are all covered.
        let off_diag_hole = ring(21.0, 9.0, 27.0, 15.0);
        assert!(off_diag_hole.covers_xz(20.0, 10.0));
        assert!(off_diag_hole.covers_xz(15.0, 15.0));
        assert!(should_keep_floor_model_triangle(t0.0, t0.1, t0.2, Some(&off_diag_hole)));

        let solid = XzCoverage::new(&rect_tris(0.0, 0.0, 30.0, 30.0, 0.0));
        assert!(!should_keep_floor_model_triangle(t0.0, t0.1, t0.2, Some(&solid)));
        assert!(!should_keep_floor_model_triangle(t1.0, t1.1, t1.2, Some(&solid)));
    }

    #[test]
    fn planar_floor_model_gaps_skips_missing_model_and_negative_caches() {
        use serde_json::json;

        struct CountingMissingSource {
            reads: HashMap<String, usize>,
        }
        impl AssetSource for CountingMissingSource {
            fn read(&mut self, name: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
                *self.reads.entry(name.to_string()).or_default() += 1;
                Err(d2r_assets::Error(format!("missing: {name}")))
            }
        }

        let shared = GroundShared::new([0.0, 0.0, 0.0]);
        shared.floor_models.lock().unwrap().insert(
            "valid.model".into(),
            Ok(Arc::new(ModelGround {
                parts: vec![TerrainPart {
                    name: "floor".into(),
                    render_layer: 1,
                    positions: vec![[0.0, 0.2, 0.0], [4.0, 0.2, 0.0], [0.0, 0.2, 4.0]],
                    indices: vec![0, 1, 2],
                }],
            })),
        );
        let piece = AssembledPiece::from_json(&json!({
            "placements": [
                {
                    "resolvedModel": "missing.model",
                    "model": { "floorModel": true, "visibleLayers": 1 },
                    "transformChain": [],
                    "components": [],
                    "offsetWorld": [0, 0, 0]
                },
                {
                    "resolvedModel": "missing.model",
                    "model": { "floorModel": true, "visibleLayers": 1 },
                    "transformChain": [],
                    "components": [],
                    "offsetWorld": [10, 0, 0]
                },
                {
                    "resolvedModel": "valid.model",
                    "model": { "floorModel": true },
                    "transformChain": [],
                    "components": [],
                    "offsetWorld": [0, 0, 0]
                },
                {
                    "resolvedModel": "valid.model",
                    "model": { "floorModel": true, "visibleLayers": 0 },
                    "transformChain": [],
                    "components": [],
                    "offsetWorld": [20, 0, 0]
                }
            ]
        }))
        .unwrap();

        let mut source = CountingMissingSource { reads: HashMap::new() };
        let gaps = planar_floor_model_gaps(&piece, &shared, &mut source, None).unwrap();
        assert_eq!(gaps.unsupported_fixtures, 2);
        assert_eq!(source.reads.get("missing.model"), Some(&1));
        assert_eq!(gaps.triangles.len(), 1);
        assert_eq!(gaps.receipts.len(), 1);
        assert_eq!(gaps.receipts[0].kind, ReceiptKind::FloorModel);
        assert_eq!(gaps.receipts[0].source, "valid.model");
    }

    #[test]
    fn floor_model_technique_filter() {
        use d2r_assets::model::{SourceModel, TextureMaps, TopologyGroup};

        let set = |items: &[Option<&str>]| -> BTreeSet<Option<String>> {
            items.iter().map(|s| s.map(str::to_string)).collect()
        };
        assert!(!model::is_floor_model_group_technique(Some("TerrainMaterial")));
        assert!(!model::is_floor_model_group_technique(Some("GrungeMaterial")));
        assert!(model::is_floor_model_group_technique(Some("StandardMaterial")));
        assert!(model::is_floor_model_group_technique(None));

        assert!(!model::is_floor_model_techniques(&set(&[Some("TerrainMaterial")])));
        assert!(!model::is_floor_model_techniques(&set(&[Some("GrungeMaterial")])));
        assert!(!model::is_floor_model_techniques(&set(&[Some("TerrainMaterial"), Some("GrungeMaterial")])));
        assert!(model::is_floor_model_techniques(&set(&[Some("StandardMaterial")])));
        assert!(model::is_floor_model_techniques(&set(&[])));
        assert!(model::is_floor_model_techniques(&set(&[Some("StandardMaterial"), Some("GrungeMaterial")])));

        let grp = |first: u32, count: u32, tech: Option<&str>| TopologyGroup {
            first_index: first,
            index_count: count,
            material: 0,
            material_name: String::new(),
            texture_maps: TextureMaps::new(),
            technique: tech.map(str::to_string),
        };
        let mesh_indices = vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        let groups = vec![
            grp(0, 3, Some("TerrainMaterial")),
            grp(3, 3, Some("StandardMaterial")),
            grp(6, 3, Some("GrungeMaterial")),
            grp(9, 3, None),
        ];
        let kept = model::collect_floor_model_indices(&groups, &mesh_indices).unwrap();
        assert_eq!(kept, vec![3, 4, 5, 9, 10, 11]);
        assert!(model::collect_floor_model_indices(&[grp(10, 6, Some("StandardMaterial"))], &mesh_indices).is_err());

        let proxy_only = model::shadow_proxy_only_meshes(&[
            SourceModel { name: "proxy".into(), shadow_proxy: Some(1.0), lod_level: None, meshes: vec!["shadow_only".into(), "shared".into()] },
            SourceModel { name: "visible".into(), shadow_proxy: Some(0.0), lod_level: Some(0.0), meshes: vec!["shared".into(), "vis_only".into()] },
        ]);
        assert!(proxy_only.contains("shadow_only"));
        assert!(!proxy_only.contains("shared"));
        assert!(!proxy_only.contains("vis_only"));
    }

    fn sample_max_y(tris: &[[[f32; 3]; 3]], x: f64, z: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        for [a, b, c] in tris {
            let (ax, ay, az) = (a[0] as f64, a[1] as f64, a[2] as f64);
            let (bx, by, bz) = (b[0] as f64, b[1] as f64, b[2] as f64);
            let (cx, cy, cz) = (c[0] as f64, c[1] as f64, c[2] as f64);
            let det = (bx - ax) * (cz - az) - (bz - az) * (cx - ax);
            if det.abs() <= 1e-10 {
                continue;
            }
            let w0 = ((bx - ax) * (z - az) - (bz - az) * (x - ax)) / det;
            let w1 = ((cx - bx) * (z - bz) - (cz - bz) * (x - bx)) / det;
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1e-5 && w1 >= -1e-5 && w2 >= -1e-5 {
                let y = w1 * ay + w2 * by + w0 * cy;
                best = Some(best.map_or(y, |cur| cur.max(y)));
            }
        }
        best
    }

    struct GameFilesSource(&'static d2r_assets::gamefiles::GameFiles);
    impl AssetSource for GameFilesSource {
        fn read(&mut self, name: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            let bytes = self.0.read(name)?;
            Ok(d2r_assets::source::AssetBytes::new(name, bytes))
        }
    }

    #[test]
    #[ignore = "requires D2R_GAME_FILES (installed game storage)"]
    fn casc_cottage_floor_model_gaps() {
        use crate::generation::assembly::{AssemblyInputs, DefinitionReader, InstalledCatalog, PresetFiles, assemble_typed};
        use crate::generation::window_packets::PRESET_ANCHOR;
        use serde_json::json;

        let gf = d2r_assets::gamefiles::require();
        let catalog = InstalledCatalog::from_paths(gf.paths().map(str::to_owned));
        let mut src = GameFilesSource(gf);
        let shared = GroundShared::new(PRESET_ANCHOR);

        let cottages = ["cott1", "cott1a", "cott2", "cott2a", "cott3", "cott3a", "cott4", "cott4a", "cott5", "cott5a"];
        let mut checked = 0usize;
        for slug in cottages {
            let rel_json = format!("data/hd/env/preset/act1/outdoors/{slug}.json");
            if !catalog.contains(&rel_json) {
                continue;
            }
            checked += 1;
            let txt = format!("Name\tDef\tFile1\tFile2\tFile3\tFile4\tFile5\tFile6\nC\t1\tact1\\outdoors\\{slug}.ds1\t\t\t\t\t\n");
            let presets = PresetFiles::from_lvlprest_txt(&txt).unwrap();
            let inputs = AssemblyInputs { catalog: &catalog, presets: &presets };
            let layout = json!({"seed": 1, "gridWidth": 1, "gridHeight": 1, "tiles": [{"def": 1, "fileIndex": 0, "x": 0, "y": 0}]});
            let piece = {
                let mut reader = DefinitionReader::new(&mut src);
                assemble_typed(&layout, [0, 0], &inputs, &mut reader).unwrap()
            };
            let phys = planar_floor_physics(&piece, &shared, &mut src).unwrap();
            let gaps = planar_floor_model_gaps(&piece, &shared, &mut src, Some(&phys)).unwrap();
            assert!(!gaps.triangles.is_empty(), "{slug}: expected non-empty gap triangles");
            assert!(gaps.receipts.iter().all(|r| r.kind == ReceiptKind::FloorModel));

            let max_y = gaps
                .triangles
                .iter()
                .flat_map(|t| t.iter().map(|v| v[1]))
                .fold(f32::NEG_INFINITY, f32::max);
            assert!(max_y < 1.0, "{slug}: expected floor gap max Y < 1.0, got {max_y}");

            let phys_cov = XzCoverage::new(&phys.triangles);
            let mut hole_samples = 0usize;
            for tri in &gaps.triangles {
                let cx = ((tri[0][0] + tri[1][0] + tri[2][0]) / 3.0) as f64;
                let cz = ((tri[0][2] + tri[1][2] + tri[2][2]) / 3.0) as f64;
                if !phys_cov.covers_xz(cx, cz) {
                    let y = sample_max_y(&gaps.triangles, cx, cz).unwrap_or_else(|| panic!("{slug}: uncovered gap centroid ({cx}, {cz})"));
                    assert!(y < 1.0, "{slug}: gap centroid ({cx}, {cz}) had y={y} >= 1.0");
                    hole_samples += 1;
                }
            }
            assert!(hole_samples > 0, "{slug}: expected uncovered interior hole samples");
            eprintln!("{slug}: phys={} tris, gaps={} tris, max_y={max_y:.3}, hole_samples={hole_samples}", phys.triangles.len(), gaps.triangles.len());
        }
        assert!(checked >= 5, "expected at least 5 cottage presets, checked {checked}");
    }

    #[test]
    #[ignore = "requires D2R_GAME_FILES (installed game storage)"]
    fn casc_all_act_floor_models_parse_cleanly() {
        use crate::generation::assembly::InstalledCatalog;

        let gf = d2r_assets::gamefiles::require();
        let catalog = InstalledCatalog::from_paths(gf.paths().map(str::to_owned));
        let mut floor_models: BTreeSet<String> = BTreeSet::new();

        fn collect(v: &Value, out: &mut BTreeSet<String>) {
            match v {
                Value::Object(map) => {
                    if map.get("type").and_then(Value::as_str) == Some("ModelDefinitionComponent")
                        && map.get("floorModel").and_then(Value::as_bool) == Some(true)
                        && let Some(f) = map.get("filename").and_then(Value::as_str)
                        && !f.is_empty()
                    {
                        out.insert(f.to_ascii_lowercase());
                    }
                    for val in map.values() {
                        collect(val, out);
                    }
                }
                Value::Array(arr) => {
                    for val in arr {
                        collect(val, out);
                    }
                }
                _ => {}
            }
        }

        let json_paths: Vec<String> = gf
            .paths()
            .filter(|p| p.starts_with("data/hd/env/preset/act") && p.ends_with(".json"))
            .map(str::to_owned)
            .collect();
        for p in &json_paths {
            let Ok(bytes) = gf.read(p) else { continue };
            if !bytes.windows(10).any(|w| w == b"floorModel") {
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
            collect(&v, &mut floor_models);
        }

        let mut checked = 0usize;
        let mut errors = Vec::new();
        for logical in &floor_models {
            let resolved = if catalog.contains(logical) {
                logical.clone()
            } else {
                let lod0 = format!("{}_lod0.model", logical.strip_suffix(".model").unwrap_or(logical));
                if catalog.contains(&lod0) { lod0 } else { continue }
            };
            checked += 1;
            match gf.read(&resolved).map_err(|e| GroundError(e.to_string())).and_then(|b| model::read_floor_model(&b)) {
                Ok(_) => {}
                Err(e) => errors.push(format!("{resolved}: {e}")),
            }
        }
        eprintln!("scanned {} env json files, {} unique floorModel paths ({} installed), {} errors", json_paths.len(), floor_models.len(), checked, errors.len());
        assert!(checked > 0, "expected installed floorModel assets");
        assert!(errors.is_empty(), "floorModel parse errors:\n{}", errors.join("\n"));
    }
}
