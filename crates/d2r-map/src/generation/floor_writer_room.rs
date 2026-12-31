//! The HD floor mask writer's per-room input as the D2R
//! build makes it: the room seed when the writer runs and the room's floor entry list in its order.
//!
//! Source (STATIC, D2R; no in-game check):
//! - The writer seeds MT19937 from the room seed field (`0` becomes `1`). It runs on the client after the room's
//!   tile build, so it reads the tile build's final seed state: the init seed re-seeded with high 666, stepped once
//!   per PickTile with a positive rarity total and once per bit-2 border merge, over the floor layers (filler on
//!   layer 0 when LvlPrest FillBlanks), then every wall layer, then the shadow layer. The town substitution pass
//!   (LvlPrest Def 1 and 108) walks grids that this build function never fills, so it makes no draw.
//! - The list is the room's floor entry array in append order. RoomCellBuild appends one entry per floor
//!   PickTile: a floor cell (bit 1), the hidden blank floor, the layer-0 filler, and a bit-2 border cell that no
//!   built neighbour holds (Bit2New). A border merge appends nothing. After the build the array is resized to the
//!   appended count, and the writer makes one draw per entry. Entry position = cell - room origin, so the border
//!   row and column (local x = w or y = h) are in the list.
//! - LvlPrest Animate is a separate frame-ordinal pass after the ordinary weighted picks. The installed
//!   lava frames share one DT1 path per key and have no matching path-mask rules. The writer keeps the
//!   original floor entry. Custom animated libraries with per-frame mask differences remain unresolved.
//!
//! HYPOTHESES / AUTHORED (labelled in the output):
//! - The bit-2 border path follows [`BorderPolicy`] as the variant tile picks do (default: no neighbour built);
//!   the room activation order that decides it is UNRESOLVED.
//! - A record is kept only for an entry inside the room's rect; an entry on the border row or column beyond the
//!   rect still takes its writer draw (AUTHORED owner rule: which room's write survives on a shared border tile
//!   depends on the same activation order).
//! - An entry whose PickTile found no candidate (the (10, 0, 0) fallback) takes its draw and writes no record.
//! - Rooms whose build reaches an untraced helper (orientation 10/11 walls with style < 8, hidden orientation
//!   10/11 walls that add floor entries, orientation 8/9 unit rolls) are UNRESOLVED; the caller keeps the
//!   previous behaviour for them and reports them.
//!
//! Generated (out) rooms keep the previous input: their tile-build seed is not in the layout (open).
//!
//! Off switch: `D2R_FLOOR_WRITER=0` restores the initial-seed, 8 x 8 row-major writer input.
use super::ds1::LayerKind;
use super::outdoor_official::Rng;
use super::special_tiles::{
    BorderPolicy, FILLER_CELL, PickReader, PickTables, pick_tile, pick_tile_indexed_raw,
    room_cell_build_indexed_nocands, room_cell_build_with, tiles_path,
};
use d2r_assets::source::AssetSource;
use std::sync::Arc;

/// `D2R_FLOOR_WRITER=0` turns the post-build writer input off.
pub const FLOOR_WRITER_ENV: &str = "D2R_FLOOR_WRITER";

/// loadperf Report 79: O(1) DT1 index for `preset_room_writer` + `floors.rs` (`interior` /
/// `presets`), avoiding O(tiles * DT1_entries) linear scans across all preset rooms.
/// `D2R_FLOORS_INDEX=0`: legacy linear scans.
pub const FLOORS_INDEX_ENV: &str = "D2R_FLOORS_INDEX";
pub fn floors_index_for(v: Option<&str>) -> bool {
    v.map(str::trim) != Some("0")
}
pub fn floors_index_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| floors_index_for(std::env::var(FLOORS_INDEX_ENV).ok().as_deref()))
}

pub fn enabled() -> bool {
    std::env::var(FLOOR_WRITER_ENV).map_or(true, |v| v.trim() != "0")
}

/// The rule string of the records this input produced.
pub const FLOOR_WRITER_RULE: &str = "floor writer input: room seed after the full tile build (floor layers, wall layers, shadow), \
floor entries in build order including border and filler entries (STATIC); bit-2 border path by \
BorderPolicy (room activation order UNRESOLVED); records only inside the room rect (AUTHORED)";

/// One floor entry of a room's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterEntry {
    /// Room-local tile (0..=w, 0..=h).
    pub tile: [i64; 2],
    /// The picked tile's style and sequence (the writer reads them from the entry's DT1 tile).
    pub style: i64,
    pub sequence: i64,
    /// The picked tile's DT1 path (`data/global/tiles/...`); None for the (10, 0, 0) fallback.
    pub dt1: Option<String>,
    /// `floor`, `blank`, `filler`, `bit2-new` or `warp-lit` (the lit warp helper's floor entries).
    pub via: &'static str,
    /// Inside the room rect (local x < w and y < h).
    pub inside: bool,
    /// Entry flags (+0x18), the bits the border path reads ([`add_flags`]): bit 0 ends a merge into the entry at
    /// once; bits 14..16 restrict which border cells find the entry.
    pub flags: u32,
}

/// The writer input of one room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriterRoom {
    /// The room seed field when the writer runs (low word of the final tile-build state).
    pub seed: u32,
    /// High word of the same state (the next step's addend).
    pub high: u32,
    pub entries: Vec<WriterEntry>,
    /// Tile-build seed steps (for logs).
    pub draws: u64,
}

/// One preset room's build input.
pub struct PresetRoomBuild<'a> {
    pub level_type: i64,
    pub level_id: i64,
    pub def: i64,
    /// `data/global/tiles/...` DS1 path.
    pub ds1_path: &'a str,
    /// Room rect inside the instance: `[x0, y0, w, h]` in tiles.
    pub rect: [i64; 4],
    /// The room's init seed (`presetRooms[].initSeed`).
    pub init_seed: u32,
}

/// The preset room's DS1 path from LvlPrest `File{fileIndex+1}`, or None.
pub fn preset_ds1_path(tables: &PickTables, def: i64, file_index: i64) -> Option<String> {
    let (_, _, files) = tables.preset_flags(def)?;
    let f = usize::try_from(file_index).ok().and_then(|i| files.get(i))?;
    (!f.is_empty() && f != "0").then(|| tiles_path(f))
}

/// loadperf Report 80: pre-resolved per-preset-tile DS1/DT1/index context hoisted once per
/// preset tile across all its 8x8 rooms instead of re-fetching `ds1`, `room_dt1_list`, `dt1`, and
/// `dt1_index` on every room.
pub(crate) struct PresetTilePickCtx {
    pub(crate) kill_edge: bool,
    pub(crate) fill_blanks: bool,
    /// The preset level init builds every room at act load ([`init_built`] of the Def's
    /// LvlPrest `AutoMap` and `LevelId`).
    pub(crate) init_built: bool,
    pub(crate) ds1: Arc<super::ds1::Ds1>,
    pub(crate) list: Vec<(String, Arc<Vec<super::collision::Dt1Tile>>)>,
    pub(crate) dt1_idx: Option<Arc<super::special_tiles::Dt1Index>>,
    /// [`PickTables::warp_quiet`] of the level the instance is placed in (None for an unknown level).
    pub(crate) warps: Option<[bool; 8]>,
    /// audit_action: LvlPrest `Scan` of the Def (the map scan sets the rooms' warp-slot flags).
    pub(crate) scan: bool,
}

impl PresetTilePickCtx {
    pub(crate) fn load(
        tables: &PickTables,
        reader: &mut PickReader,
        src: &mut dyn AssetSource,
        level_type: i64,
        level_id: i64,
        def: i64,
        ds1_path: &str,
    ) -> Result<Self, String> {
        let (kill_edge, fill_blanks, _) = tables.preset_flags(def).ok_or_else(|| format!("LvlPrest has no Def {def}"))?;
        let ds1 = reader.ds1(src, ds1_path).map_err(|e| e.0)?;
        let list: Vec<(String, Arc<Vec<super::collision::Dt1Tile>>)> = tables
            .room_dt1_list(level_type, def)
            .map_err(|e| e.0)?
            .into_iter()
            .map(|p| reader.dt1(src, &p).map(|v| (p, v)).map_err(|e| e.0))
            .collect::<Result<_, _>>()?;
        let dt1_idx = floors_index_on().then(|| reader.dt1_index(&list));
        let init_built = tables.preset_automap(def).is_some_and(|(a, l)| init_built(l, a));
        let warps = tables.warp_quiet(level_id);
        let scan = tables.preset_scan(def);
        Ok(Self { kill_edge, fill_blanks, init_built, ds1, list, dt1_idx, warps, scan })
    }
}

/// The writer input of a preset room. `Err` names the untraced branch (UNRESOLVED room).
pub fn preset_room_writer(
    tables: &PickTables,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    b: &PresetRoomBuild,
    policy: BorderPolicy,
) -> Result<WriterRoom, String> {
    let ctx = PresetTilePickCtx::load(tables, reader, src, b.level_type, b.level_id, b.def, b.ds1_path)?;
    preset_room_writer_with_ctx(&ctx, b.level_id, b.rect, b.init_seed, policy)
}

pub(crate) fn preset_room_writer_with_ctx(
    ctx: &PresetTilePickCtx,
    level_id: i64,
    rect: [i64; 4],
    init_seed: u32,
    policy: BorderPolicy,
) -> Result<WriterRoom, String> {
    let mut rng = Rng::init(init_seed);
    let (entries, _) = build_room(ctx, level_id, rect, &mut rng, &mut |_, _, _| Ok((policy, false)))?;
    Ok(WriterRoom { seed: rng.low, high: rng.high, entries, draws: rng.draws })
}

/// The bit-2 border hook of [`build_room`]: (room-local cell, border-path orientation, border-path cell) ->
/// the policy of this one cell. A hook may act on other rooms (fworder: the merge into a built neighbour).
/// Border hook: (room-local tile, merged-path orientation po, cell) -> the policy, and whether the merge adds a
/// Bit2New orientation 3 on the room (PickTile 3 and 4 on R, wall entries o3 and o4; merge).
type BorderHook<'h> = dyn FnMut([i64; 2], i32, u32) -> Result<(BorderPolicy, bool), String> + 'h;

/// A wall/shadow entry: room-local tile, orientation, entry flags (see [`WriterEntry::flags`]).
type Other = ([i64; 2], i32, u32);

/// The entry flag bits the add helper ORs in for orientation `o` and `cell` that the border path reads
/// (STATIC): orientation != 13 -> ((cell >> 18 & 3) + 1) << 14; cell bit 7 -> bit 0.
pub(crate) fn add_flags(o: i32, cell: u32) -> u32 {
    let field = if o != 13 { ((cell >> 18 & 3) << 14) + 0x4000 } else { 0 };
    field | u32::from(cell & 0x80 != 0)
}

/// The border path's entry test: orientation != 4, orientation 13 or the cell without bit 27, and
/// flags bits 14..16 clear or equal to (cell >> 18 & 3) + 1.
fn border_finds(eo: i32, flags: u32, c: u32) -> bool {
    eo != 4 && (eo == 13 || c & 0x0800_0000 == 0) && (flags & 0x1_c000 == 0 || (flags >> 14 & 7) == (c >> 18 & 3) + 1)
}

/// The tile list a room picks from (DT1 list, optional floor index).
#[derive(Clone, Copy)]
pub(crate) struct Pick<'c> {
    list: &'c [(String, Arc<Vec<super::collision::Dt1Tile>>)],
    idx: Option<&'c super::special_tiles::Dt1Index>,
    /// Per style: the orientation 10/11 warp helpers make no draw (None = unknown level: UNRESOLVED as before).
    warps: Option<[bool; 8]>,
    /// The room's warp-slot flags when they are known (a preset room whose Def has `Scan`), and its size.
    room: Option<WarpRoom>,
}

/// audit_action: what the lit warp helper needs from the room being built.
#[derive(Clone, Copy)]
struct WarpRoom {
    /// Warp-slot flags `0x10 << m` of the room from the map scan (`DRLG_PresetMapScan`, warps.md § D1): an
    /// orientation 10/11 cell of style m < 8 with sequence 0 or 4 or the hidden bit in the room's 8 x 8 DS1 block.
    slots: u32,
    /// Room width and height (tiles).
    wh: [i64; 2],
}

impl PresetTilePickCtx {
    fn pick_room_tile(&self) -> Pick<'_> {
        Pick { list: &self.list, idx: self.dt1_idx.as_deref(), warps: self.warps, room: None }
    }

    /// The map scan's warp-slot flags of the DS1 block `block` (8 x 8 tiles; over `width - 1` x `height - 1`, every
    /// wall layer). Only meaningful when the Def has `Scan`.
    fn scan_slots(&self, block: [i64; 2]) -> u32 {
        let d = &self.ds1;
        let gw = d.width as i64;
        let (sx, sy) = (d.width as i64 - 1, d.height as i64 - 1);
        let walls: Vec<&super::ds1::Layer> = d.layers.iter().filter(|l| l.kind == LayerKind::Wall).collect();
        let mut bits = 0u32;
        for pair in walls.chunks(2) {
            let [wl, ol] = pair else { continue };
            for y in (block[1] * 8)..((block[1] * 8 + 8).min(sy)) {
                for x in (block[0] * 8)..((block[0] * 8 + 8).min(sx)) {
                    let k = (y * gw + x) as usize;
                    let (Some(&c), Some(&o)) = (wl.values.get(k), ol.values.get(k)) else { continue };
                    let o = o & 0xFF;
                    let (m, sub) = (c >> 20 & 0x3F, c >> 8 & 0xFF);
                    if (o == 10 || o == 11) && m < 8 && (sub == 0 || sub == 4 || c & 0x8000_0000 != 0) {
                        bits |= 0x10 << m;
                    }
                }
            }
        }
        bits
    }
}

/// The bit-2 path of one cell as RoomCellBuild takes it: None (no border path), or (po, c) for the hook.
fn border_path(o: i32, raw: u32) -> Option<(i32, u32)> {
    let (m, s) = (raw >> 20 & 0x3F, raw >> 8 & 0xFF);
    if (o == 10 || o == 11) && m >= 8 {
        return None;
    }
    let blank = o == 0 && m == 30 && s <= 1;
    let cell = if blank { raw | 0x8000_0000 } else { raw };
    if cell & 0x8000_0000 != 0 && matches!(o, 8..=11) {
        return None;
    }
    if cell & 0x4 == 0 {
        return None;
    }
    let shadow = cell & 0x8800_0000 == 0x0800_0000;
    if cell & 0x3 == 0 && !shadow {
        return None;
    }
    Some(if cell & 0x2 != 0 {
        (0, if blank { cell & !0x80 } else { cell })
    } else if cell & 0x1 != 0 {
        (o, cell)
    } else {
        (13, cell)
    })
}

/// Wall/shadow entries a cell adds when it does not merge (floor entries come back from the cell build).
fn add_others(others: &mut Vec<Other>, t: [i64; 2], o: i32, raw: u32, bp: Option<(i32, u32)>, policy: BorderPolicy, inside: bool) {
    let (m, s) = (raw >> 20 & 0x3F, raw >> 8 & 0xFF);
    if (o == 10 || o == 11) && m >= 8 {
        return;
    }
    let hidden = raw & 0x8000_0000 != 0 || (o == 0 && m == 30 && s <= 1);
    // Hidden orientation 8/9 adds nothing; hidden 10/11 ends the cell after the warp helpers.
    if hidden && matches!(o, 8..=11) {
        return;
    }
    let mut wall = |w: i32, c: u32| {
        others.push((t, w, add_flags(w, c)));
        if w == 3 {
            others.push((t, 4, add_flags(4, c)));
        }
    };
    match bp {
        Some((po, c)) => {
            if matches!(policy, BorderPolicy::NeighbourBuilt | BorderPolicy::Merged) || c & 0x2 != 0 {
                return;
            }
            if c & 0x1 != 0 {
                if !((po == 10 || po == 11) && !inside) {
                    wall(po, c);
                }
            } else {
                others.push((t, 13, add_flags(13, c)));
            }
        }
        None => {
            if raw & 0x4 != 0 {
                return;
            }
            if raw & 0x1 != 0 {
                wall(o, raw);
            }
            if raw & 0x0800_0000 != 0 {
                others.push((t, 13, add_flags(13, raw)));
            }
        }
    }
}

/// One RoomCellBuild call of a room build with the border hook: the cell's floor entry (if any) and its
/// wall/shadow entries in append order. `blank_via`: a floor-layer blank floor reports via "blank".
#[allow(clippy::too_many_arguments)]
fn build_cell(
    pick: Pick<'_>,
    level_id: i64,
    t: [i64; 2],
    o: i32,
    cell: u32,
    inside: bool,
    blank_via: bool,
    rng: &mut Rng,
    hook: &mut BorderHook,
    entries: &mut Vec<WriterEntry>,
    others: &mut Vec<Other>,
) -> Result<(), String> {
    let bp = border_path(o, cell);
    let (policy, bit2new3) = match bp {
        Some((po, c)) => hook(t, po, c)?,
        None => (BorderPolicy::NoNeighbourBuilt, false),
    };
    let mut quiet = (o == 10 || o == 11) && pick.warps.is_some_and(|w| w.get((cell >> 20 & 0x3F) as usize).copied().unwrap_or(false));
    // audit_action, hidden orientation 10/11 of a lit warp: draws when the room's warp tile list
    // holds the warp, i.e. when the room has the slot flag (DRLGROOM_LinkNearRoomsByWarp adds a node per
    // flag bit 4..11 through WarpPairLink, skipped in level 133) and the destination level has a paired
    // room (HYPOTHESIS: the pairing finds one; WarpPairLink builds the destination level on demand).
    let mut lit_hidden = None;
    let (m, sub) = (cell >> 20 & 0x3F, cell >> 8 & 0xFF);
    if (o == 10 || o == 11) && m < 8 && cell & 0x8000_0000 != 0 && !quiet && pick.warps.is_some() {
        match pick.room {
            // This level never links warp rooms, even if the table names a lit warp.
            // Generated rooms can lack slot metadata, which cannot change that result.
            _ if level_id == 133 => quiet = true,
            Some(r) if r.slots & (0x10 << m) == 0 => quiet = true,
            Some(r) => {
                quiet = true;
                lit_hidden = Some(r);
            }
            None => return Err(format!("hidden orientation {o} cell of a lit warp (the room's warp-slot flags are not known: no LvlPrest Scan)")),
        }
    }
    let out = match pick.idx {
        Some(idx) => room_cell_build_indexed_nocands(pick.list, idx, o, cell, level_id, inside, policy, quiet, rng),
        None => room_cell_build_with(pick.list, None, o, cell, level_id, inside, policy, quiet, rng).map(|o| o.map(|(p, _, via)| (p, via))),
    }?;
    add_others(others, t, o, cell, bp, policy, inside);
    if let Some(r) = lit_hidden {
        // Four PickTile(R, 0, style = the cell's sequence, sequence 4 + i) with floor entries at (x - 1, y - 1) + the
        // table (0,0) (1,0) (0,1) (1,1), floor add, entry flags |= 8.
        for (i, d) in [[0i64, 0], [1, 0], [0, 1], [1, 1]].into_iter().enumerate() {
            let c = sub << 20 | (4 + i as u32) << 8;
            let p = pick_room_tile(pick, 0, c, rng);
            let tile = [t[0] - 1 + d[0], t[1] - 1 + d[1]];
            let inside = (0..r.wh[0]).contains(&tile[0]) && (0..r.wh[1]).contains(&tile[1]);
            let mut e = entry(tile, p.as_ref(), "warp-lit", inside);
            e.flags = add_flags(0, c) | 8;
            entries.push(e);
        }
    }
    if bit2new3 {
        // Merge: entry orientation != 3 merged to 3 -> Bit2New(R, 3): PickTile(R, 3) then the wall add's
        // PickTile(R, 4), after the inline step.
        let c = bp.map_or(0, |(_, c)| c);
        pick_room_tile(pick, 3, c, rng);
        pick_room_tile(pick, 4, c, rng);
        others.push((t, 3, add_flags(3, c)));
        others.push((t, 4, add_flags(4, c)));
    }
    if let Some((p, via)) = out {
        let (m, s) = (cell >> 20 & 0x3F, cell >> 8 & 0xFF);
        let via = if blank_via && via == "floor" && m == 30 && s <= 1 { "blank" } else { via };
        let mut e = entry(t, p.as_ref(), via, inside);
        // The cell the entry was added with: the bit-2 path's (blank floor without bit 7), else the cell.
        e.flags = match (via, bp) {
            ("bit2-new", Some((_, c))) => add_flags(0, c),
            _ => add_flags(0, cell),
        };
        entries.push(e);
    }
    Ok(())
}

/// The tile build of one preset room on `rng` (re-seeded by the caller). Returns the floor entries in append
/// order and the wall/shadow entries (room-local tile, orientation) in append order, for the neighbour lookup of
/// the border path. Wall/shadow entries follow the cell bits as RoomCellBuild adds them (STATIC); a PickTile without a
/// candidate is counted as an entry (HYPOTHESIS).
fn build_room(
    ctx: &PresetTilePickCtx,
    level_id: i64,
    rect: [i64; 4],
    rng: &mut Rng,
    hook: &mut BorderHook,
) -> Result<(Vec<WriterEntry>, Vec<Other>), String> {
    let mut others: Vec<Other> = Vec::new();
    let [rx, ry, w, h] = rect;
    let mut pick = ctx.pick_room_tile();
    if ctx.scan {
        pick.room = Some(WarpRoom { slots: ctx.scan_slots([rx / 8, ry / 8]), wh: [w, h] });
    }
    let (kill_edge, fill_blanks) = (ctx.kill_edge, ctx.fill_blanks);
    let d = &ctx.ds1;
    let gw = d.width as i64;
    let ps = [d.width as i64 - 1, d.height as i64 - 1];
    let kx = kill_edge && rx + w == ps[0];
    let ky = kill_edge && ry + h == ps[1];
    let (cols, rows) = (w + if kx { 0 } else { 1 }, h + if ky { 0 } else { 1 });
    let cell_at = |values: &[u32], i: i64, j: i64| -> u32 { values.get(((ry + j) * gw + rx + i) as usize).copied().unwrap_or(0) };
    let border = |i: i64, j: i64| i == 0 || i == w || j == 0 || j == h;
    let mut entries = Vec::new();

    // Floor layers, DS1 order; border cells ORed with 0x84; filler on layer 0.
    let floors: Vec<&Vec<u32>> = d.layers.iter().filter(|l| l.kind == LayerKind::Floor).map(|l| &l.values).collect();
    for (f, values) in floors.iter().enumerate() {
        let filler = f == 0 && fill_blanks;
        for j in 0..rows {
            for i in 0..cols {
                let raw = cell_at(values, i, j);
                let cell = if border(i, j) { raw | 0x84 } else { raw };
                let inside = i < w && j < h;
                let (m, s) = (cell >> 20 & 0x3F, cell >> 8 & 0xFF);
                let blank = m == 30 && s <= 1;
                let hidden = blank || cell & 0x8000_0000 != 0;
                let shadow = cell & 0x8800_0000 == 0x0800_0000 && !hidden;
                let bit2_path = cell & 0x4 != 0 && (cell & 0x3 != 0 || shadow);
                if bit2_path && cell & 0x2 == 0 && cell & 0x1 != 0 {
                    // Bit2New with orientation 0 would append this wall-bit cell to the floor list.
                    return Err(format!("floor layer {f} cell [{i}, {j}]: border wall bit without floor bit on a floor layer (no stock case)"));
                }
                if filler && inside && cell & 0x2 == 0 && !bit2_path {
                    let p = pick_room_tile(pick, 0, FILLER_CELL, rng);
                    entries.push(entry([i, j], p.as_ref(), "filler", inside));
                }
                build_cell(pick, level_id, [i, j], 0, cell, inside, true, rng, hook, &mut entries, &mut others)
                    .map_err(|e| format!("floor layer {f} cell [{i}, {j}]: {e}"))?;
            }
        }
    }

    // Wall layers (wall + orientation pairs in stream order); only wall layer 0 has its border ORed with 0x84.
    let walls: Vec<&super::ds1::Layer> = d.layers.iter().filter(|l| l.kind == LayerKind::Wall).collect();
    for (n, pair) in walls.chunks(2).enumerate() {
        let [wl, ol] = pair else { return Err(format!("wall layer {n} without orientation layer")) };
        for j in 0..rows {
            for i in 0..cols {
                let raw = cell_at(&wl.values, i, j);
                let cell = if n == 0 && border(i, j) { raw | 0x84 } else { raw };
                let o = cell_at(&ol.values, i, j);
                if o > 0xFF {
                    return Err(format!("wall layer {n} cell [{i}, {j}]: orientation value {o:#x} (UNRESOLVED)"));
                }
                if o == 0 && cell & 0x2 == 0 && cell & 0x1 != 0 && cell & 0x4 != 0 {
                    return Err(format!("wall layer {n} cell [{i}, {j}]: orientation 0 border wall (floor list entry UNRESOLVED)"));
                }
                // A wall-layer value with the floor bit: RoomCellBuild's floor PickTile appends a floor entry.
                build_cell(pick, level_id, [i, j], o as i32, cell, i < w && j < h, false, rng, hook, &mut entries, &mut others)
                    .map_err(|e| format!("wall layer {n} cell [{i}, {j}]: {e}"))?;
            }
        }
    }

    // Shadow layer (orientation 0, border ORed with 0x84).
    if let Some(sl) = d.layers.iter().find(|l| l.kind == LayerKind::Shadow) {
        for j in 0..rows {
            for i in 0..cols {
                let raw = cell_at(&sl.values, i, j);
                let cell = if border(i, j) { raw | 0x84 } else { raw };
                build_cell(pick, level_id, [i, j], 0, cell, i < w && j < h, false, rng, hook, &mut entries, &mut others)
                    .map_err(|e| format!("shadow cell [{i}, {j}]: {e}"))?;
            }
        }
    }
    Ok((entries, others))
}

/// A generated (out) room's tile-build input (layout `interiorRooms`): the DT1 list of its
/// create-time mask, the 9 x 9 floor, wall and orientation grids, and the room seed after the out-room prepare.
pub(crate) struct GeneratedRoom {
    pub(crate) list: Vec<(String, Arc<Vec<super::collision::Dt1Tile>>)>,
    pub(crate) dt1_idx: Option<Arc<super::special_tiles::Dt1Index>>,
    pub(crate) floor: Vec<u32>,
    pub(crate) wall: Vec<u32>,
    pub(crate) types: Vec<u32>,
    pub(crate) seed: [u32; 2],
    /// [`super::special_tiles::PickTables::warp_quiet`] of the room's level.
    pub(crate) warps: Option<[bool; 8]>,
}

/// The tile build of a generated room (the order of [`super::special_tiles::annotate_generated_rooms`],
/// STATIC: wall pass over the 9 x 9 wall grid, rows outer, orientation from `tileType`, then the floor pass,
/// no filler) with the border hook.
fn build_generated(
    g: &GeneratedRoom,
    level_id: i64,
    rng: &mut Rng,
    hook: &mut BorderHook,
) -> Result<(Vec<WriterEntry>, Vec<Other>), String> {
    let pick = Pick { list: &g.list, idx: g.dt1_idx.as_deref(), warps: g.warps, room: None };
    let (mut entries, mut others) = (Vec::new(), Vec::new());
    for (pass, values) in [("wall", &g.wall), ("floor", &g.floor)] {
        for y in 0..9usize {
            for x in 0..9usize {
                let i = y * 9 + x;
                let o = if pass == "wall" { g.types[i] as i32 } else { 0 };
                build_cell(pick, level_id, [x as i64, y as i64], o, values[i], x < 8 && y < 8, false, rng, hook, &mut entries, &mut others)
                    .map_err(|e| format!("generated room {pass} cell [{x}, {y}]: {e}"))?;
            }
        }
    }
    Ok((entries, others))
}

/// The floor records of a preset room from the post-build writer input: None when the input is off (no tables),
/// `Err` for an UNRESOLVED room. `rules(lib)` = the room biome's `path_masks` rules of a DT1 path; `listed` = the
/// tiles the previous input recorded (a tile outside it is kept only when the writer gives it a mask record).
/// Returns (room-local tile, record) in first-entry order, inside the room rect only.
/// `rules` lends the biome's rule rows (loadperf: a copy per entry cloned every rule's JSON, most of the floor step).
#[allow(clippy::too_many_arguments)]
pub fn preset_room_records<'r>(
    tables: Option<&PickTables>,
    reader: &mut PickReader,
    src: &mut dyn AssetSource,
    b: &PresetRoomBuild,
    rules: &dyn Fn(&str) -> &'r [super::floors::MaskRule],
    roles: [u32; 3],
    listed: &[[i64; 2]],
) -> Option<Result<Vec<([i64; 2], [u32; 4])>, String>> {
    let tables = tables?;
    let room = match preset_room_writer(tables, reader, src, b, BorderPolicy::default()) {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    Some(room_records(&room, rules, roles, listed))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn preset_room_records_with_ctx<'r>(
    ctx: &PresetTilePickCtx,
    level_id: i64,
    rect: [i64; 4],
    init_seed: u32,
    rules: &dyn Fn(&str) -> &'r [super::floors::MaskRule],
    roles: [u32; 3],
    listed: &[[i64; 2]],
) -> Result<Vec<([i64; 2], [u32; 4])>, String> {
    let room = preset_room_writer_with_ctx(ctx, level_id, rect, init_seed, BorderPolicy::default())?;
    room_records(&room, rules, roles, listed)
}

/// `D2R_FW_ORDER` unset or `1` = build order and RollSeed,
/// `order` = build order only, `roll` = RollSeed only, `0` (or anything else) = the per-room input as before.
pub const FW_ORDER_ENV: &str = "D2R_FW_ORDER";

/// The parts of [`FW_ORDER_ENV`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FwOrder {
    /// Build the preset's rooms in level-list order (reverse creation order) with the per-cell border lookup.
    /// Applies only where the preset level init builds every room at act load (see [`init_built`]).
    pub order: bool,
    /// Step the room seed once after the build (RollSeed at the end of the room init).
    pub roll: bool,
}

pub fn fw_order_for(v: Option<&str>) -> FwOrder {
    match v.map(str::trim) {
        None | Some("1") | Some("on") => FwOrder { order: true, roll: true },
        Some("order") => FwOrder { order: true, roll: false },
        Some("roll") => FwOrder { order: false, roll: true },
        _ => FwOrder::default(),
    }
}

/// Read per call (the CPU A/B test switches it inside one process).
pub fn fw_order() -> FwOrder {
    fw_order_for(std::env::var(FW_ORDER_ENV).ok().as_deref())
}

/// The preset level init builds every room at act load only for a LvlPrest `AutoMap`
/// preset outside Lut Gholein (40), the Pandemonium Fortress (103) and Harrogath (109), which take the town
/// automap callback instead (STATIC; reconstruction Preset.cpp). In the installed table that leaves the Rogue
/// Encampment (Def 1) and the Kurast Docks (Def 529). Other presets are built on room activation, whose order
/// follows the player (UNRESOLVED): they keep the no-neighbour-built border policy.
pub fn init_built(level_id: i64, automap: bool) -> bool {
    automap && !matches!(level_id, 40 | 103 | 109)
}

pub const FW_ORDER_RULE: &str = "fworder: preset rooms built at level init in level-list order (reverse creation \
order; the client passes the automap callback and LvlPrest AutoMap is set), border cells merge only into an entry of an \
already-built neighbour, the first holder in the room's near list whose entry flags bits 14..16 match the cell (merge: one step on the room; an entry with flags bit 0, set when it was added with a bit-7 cell, ends there; else the merged orientation from its orientation table, \
PickTile on the neighbour for a blank floor or a changed orientation, an entry other than 3 merged to 3 adds orientation \
3 and 4 wall picks on the room), \
then RollSeed (one step when the wall or floor list is non-empty) before the writer (STATIC); \
later rebuilds after tile data is freed UNRESOLVED";

struct Built<'c> {
    /// The room's rect in the common tile frame (instance offset + rect inside the instance).
    rect: [i64; 4],
    /// Err: a built room without a tile list here (fwarrival: an init-built preset, or a room whose build stopped).
    pick: Result<Pick<'c>, String>,
    rng: Rng,
    entries: Vec<WriterEntry>,
    /// Wall/shadow entries: room-local tile and orientation.
    others: Vec<Other>,
}

fn pick_room_tile<'a>(p: Pick<'a>, o: i32, cell: u32, rng: &mut Rng) -> Option<super::special_tiles::Candidate<'a>> {
    match p.idx {
        Some(idx) => pick_tile_indexed_raw(p.list, idx, o, cell, rng).0,
        None => pick_tile(p.list, o, cell, rng).0,
    }
}

/// One room of an ordered build.
/// What an ordered room builds from.
pub(crate) enum RoomSrc<'c> {
    /// A preset room (its writer input is returned).
    Preset(&'c PresetTilePickCtx),
    /// A generated room (built for the merges of later rooms; no writer input).
    Generated(&'c GeneratedRoom),
    /// A room built without a tile list here (an init-built preset, or a missing input): a border cell of a later
    /// room that lies in it is UNRESOLVED with this reason.
    Opaque(String),
}

pub(crate) struct OrderedRoom<'c> {
    pub(crate) src: RoomSrc<'c>,
    /// The room's rect inside its preset instance (DS1 cells).
    pub(crate) local: [i64; 4],
    /// The instance origin in the common tile frame (merge geometry = offset + local).
    pub(crate) offset: [i64; 2],
    pub(crate) seed: u32,
    /// `levels.txt` Id of this room (used for orientation 8/9 and lit-warp checks).
    pub(crate) level_id: i64,
}

/// Builds `rooms` in `order`; with `merge` a border cell merges into an already-built room that holds a matching
/// entry at the cell (see [`preset_tile_writer_ordered`]); with `roll` RollSeed follows each build. Results
/// in `rooms` order; None for rooms not in `order` and rooms without a pick context.
pub(crate) fn build_ordered(
    rooms: &[OrderedRoom<'_>],
    order: &[usize],
    merge: bool,
    roll: bool,
) -> Vec<Option<Result<WriterRoom, String>>> {
    let n = rooms.len();
    let mut built: Vec<Option<Built<'_>>> = (0..n).map(|_| None).collect();
    let mut errs: Vec<Option<String>> = vec![None; n];
    let rects: Vec<[i64; 4]> = rooms.iter().map(|q| [q.offset[0] + q.local[0], q.offset[1] + q.local[1], q.local[2], q.local[3]]).collect();
    // A/B diagnostics only (not a model choice): `creation` walks the holders in creation order instead of the
    // near list, `noflags` ignores the entry flags (the r37 merge).
    let diag = std::env::var(FW_MERGE_DIAG_ENV).unwrap_or_default();
    let (by_creation, no_flags) = (diag.contains("creation"), diag.contains("noflags"));
    for &r in order {
        let room = &rooms[r];
        let rect = [room.offset[0] + room.local[0], room.offset[1] + room.local[1], room.local[2], room.local[3]];
        let mut rng = match &room.src {
            RoomSrc::Opaque(why) => {
                built[r] = Some(Built { rect, pick: Err(why.clone()), rng: Rng::init(room.seed), entries: Vec::new(), others: Vec::new() });
                continue;
            }
            RoomSrc::Preset(_) => Rng::init(room.seed),
            RoomSrc::Generated(g) => Rng { low: g.seed[0], high: g.seed[1], draws: 0, log: None },
        };
        let pick = match &room.src {
            RoomSrc::Preset(ctx) => ctx.pick_room_tile(),
            RoomSrc::Generated(g) => Pick { list: &g.list, idx: g.dt1_idx.as_deref(), warps: g.warps, room: None },
            RoomSrc::Opaque(_) => unreachable!(),
        };
        let res = if merge {
            let built_ref = &mut built;
            // The border path walks R's near array, skipping R itself.
            let walk: Vec<usize> = if by_creation { (0..n).collect() } else { near_sorted(&rects, r) };
            let walk: Vec<usize> = walk.into_iter().filter(|&j| j != r).collect();
            let mut hook = |t: [i64; 2], po: i32, c: u32| -> Result<(BorderPolicy, bool), String> {
                let (x, y) = (rect[0] + t[0], rect[1] + t[1]);
                for &j in &walk {
                    let Some(nb) = built_ref[j].as_mut() else { continue };
                    let [nx, ny, nw, nh] = nb.rect;
                    if x < nx || x > nx + nw || y < ny || y > ny + nh {
                        continue;
                    }
                    let nctx = match &nb.pick {
                        Ok(p) => *p,
                        Err(why) => return Err(format!("border cell [{x}, {y}] lies in a built room without a tile list here ({why}; merge UNRESOLVED)")),
                    };
                    let lt = [x - nx, y - ny];
                    let finds = |eo: i32, f: u32| border_finds(eo, if no_flags { 0 } else { f }, c);
                    let hit: Option<(bool, usize, i32, u32)> = if po == 0 {
                        nb.entries.iter().position(|e| e.tile == lt && finds(0, e.flags)).map(|k| (true, k, 0, nb.entries[k].flags))
                    } else {
                        nb.others.iter().position(|&(et, eo, f)| et == lt && finds(eo, f)).map(|k| (false, k, nb.others[k].1, nb.others[k].2))
                    };
                    let Some((is_floor, k, eo, flags)) = hit else { continue };
                    // Entry flags bit 0 (the entry was added with a bit-7 cell): the merge ends at once; for an
                    // orientation 8/9 entry only the add helper runs (no draw; its record is not ported).
                    if flags & 1 != 0 && !no_flags {
                        if matches!(eo, 8 | 9) {
                            nb.others[k].2 |= add_flags(eo, c);
                        }
                        return Ok((BorderPolicy::Merged, false));
                    }
                    // Merge (STATIC), entry flag bit 0 clear.
                    let row = usize::try_from(po).ok().and_then(|i| super::special_tiles::BORDER_MERGE_ROW.get(i)).copied().unwrap_or(-1);
                    let by_row = |eo: i32| -> Option<i32> {
                        match row {
                            -1 => Some(po),
                            r if r >= 0 => (eo <= 7).then(|| super::special_tiles::BORDER_MERGE_E[(r as i32 * 7 + eo) as usize] as i32),
                            _ => None,
                        }
                    };
                    let e = if c & 0x80 != 0 {
                        Some(po)
                    } else if matches!(po, 8 | 9) {
                        // R's own origin row or column keeps the orientation; elsewhere the merge ends.
                        if x == rect[0] || y == rect[1] { Some(po) } else { None }
                    } else if matches!(eo, 8 | 9) && (x == nx || y == ny) {
                        None
                    } else {
                        by_row(eo)
                    };
                    let Some(e) = e else { return Ok((BorderPolicy::Merged, false)) };
                    // Entry orientation != 3 merged to 3: Bit2New(R, 3) (done by the caller after the inline step).
                    let bit2new3 = eo != 3 && e == 3;
                    if bit2new3 {
                        if is_floor {
                            nb.entries[k].flags |= 0xc008;
                        } else {
                            nb.others[k].2 |= 0xc008;
                        }
                    }
                    // Entry orientation 3 merged to another one: flags on its second face, no draw on R. Then every
                    // case: a changed orientation or a blank floor entry takes PickTile(N, e) with N's seed.
                    let blank_floor = is_floor && nb.entries[k].style == 30 && nb.entries[k].sequence == 0;
                    if e != eo || blank_floor {
                        let p = pick_room_tile(nctx, e, c, &mut nb.rng);
                        if is_floor {
                            if e != 0 {
                                return Err(format!("floor merge to orientation {e} (UNRESOLVED)"));
                            }
                            let old = &nb.entries[k];
                            let f = old.flags;
                            nb.entries[k] = entry(old.tile, p.as_ref(), old.via, old.inside);
                            nb.entries[k].flags = f;
                        } else {
                            nb.others[k].1 = e;
                        }
                    }
                    // The add helper at the end of the merge ORs in the flags of (e, merge cell).
                    if is_floor {
                        nb.entries[k].flags |= add_flags(e, c);
                    } else {
                        nb.others[k].2 |= add_flags(e, c);
                    }
                    return Ok((BorderPolicy::Merged, bit2new3));
                }
                Ok((BorderPolicy::NoNeighbourBuilt, false))
            };
            match &room.src {
                RoomSrc::Preset(ctx) => build_room(ctx, room.level_id, room.local, &mut rng, &mut hook),
                RoomSrc::Generated(g) => build_generated(g, room.level_id, &mut rng, &mut hook),
                RoomSrc::Opaque(_) => unreachable!(),
            }
        } else {
            let mut hook = |_: [i64; 2], _: i32, _: u32| Ok((BorderPolicy::default(), false));
            match &room.src {
                RoomSrc::Preset(ctx) => build_room(ctx, room.level_id, room.local, &mut rng, &mut hook),
                RoomSrc::Generated(g) => build_generated(g, room.level_id, &mut rng, &mut hook),
                RoomSrc::Opaque(_) => unreachable!(),
            }
        };
        let (entries, others) = match res {
            Ok(v) => v,
            Err(e) => {
                // The room's tile data exists in the game; the port stops at the untraced branch.
                errs[r] = Some(e);
                (Vec::new(), Vec::new())
            }
        };
        if roll && (!entries.is_empty() || others.iter().any(|(_, o, _)| *o != 13)) {
            rng.step();
        }
        // A generated room whose build stopped holds no entries: later merges into it are UNRESOLVED.
        let pick = match (&room.src, &errs[r]) {
            (RoomSrc::Generated(_), Some(e)) => Err(format!("its generated-room build stopped: {e}")),
            _ => Ok(pick),
        };
        built[r] = Some(Built { rect, pick, rng, entries, others });
    }
    built
        .into_iter()
        .zip(errs)
        .zip(rooms)
        .map(|((b, e), room)| match (&room.src, b, e) {
            (RoomSrc::Preset(_), _, Some(e)) => Some(Err(e)),
            (RoomSrc::Preset(_) | RoomSrc::Generated(_), Some(b), None) => {
                Some(Ok(WriterRoom { seed: b.rng.low, high: b.rng.high, draws: b.rng.draws, entries: b.entries }))
            }
            (RoomSrc::Generated(_), _, Some(e)) => Some(Err(e)),
            _ => None,
        })
        .collect()
}

/// The writer input of every room of one preset instance. `rooms` = (rect inside the instance, init
/// seed) in creation order (the room loop's order). With `mode.order` the rooms are built in reverse order (the
/// level's room list is prepended on creation; the preset level init walks it and builds each AutoMap room) and a
/// border cell merges only when an already-built room holds a matching entry at the cell (the near-room walk of the
/// border path: neighbour contains the cell with inclusive edges, entry orientation != 4, orientation 13 or the
/// cell without bit 27, flags bits 14..16 clear or matching the cell's bits 18..19; an entry with flags bit 0 ends
/// the merge without draws). Several holders: the first in the building room's near-list order. Results in `rooms`
/// order.
pub(crate) fn preset_tile_writer_ordered(
    ctx: &PresetTilePickCtx,
    level_id: i64,
    rooms: &[([i64; 4], u32)],
    mode: FwOrder,
) -> Vec<Result<WriterRoom, String>> {
    let n = rooms.len();
    let ordered = mode.order && ctx.init_built;
    let order: Vec<usize> = if ordered { (0..n).rev().collect() } else { (0..n).collect() };
    let rs: Vec<OrderedRoom<'_>> = rooms.iter().map(|&(local, seed)| OrderedRoom { src: RoomSrc::Preset(ctx), local, offset: [0, 0], seed, level_id }).collect();
    build_ordered(&rs, &order, ordered, mode.roll).into_iter().map(|r| r.unwrap_or_else(|| Err("room not built".into()))).collect()
}

/// `D2R_FW_ARRIVAL=x,y` (tiles of the joined floor layout, the frame of `presetRooms`) names the
/// tile where the player arrives standing still (town start, waypoint or warp). Unset: no arrival build order.
pub const FW_ARRIVAL_ENV: &str = "D2R_FW_ARRIVAL";

pub fn fw_arrival_for(v: Option<&str>) -> Option<[i64; 2]> {
    let (x, y) = v?.trim().split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}

/// Read per call (the CPU test switches it inside one process).
pub fn fw_arrival() -> Option<[i64; 2]> {
    fw_arrival_for(std::env::var(FW_ARRIVAL_ENV).ok().as_deref())
}

/// A/B diagnostic of the border merge (`creation`, `noflags`; see [`build_ordered`]).
pub const FW_MERGE_DIAG_ENV: &str = "D2R_FW_MERGE_DIAG";

pub const FW_ARRIVAL_RULE: &str = "fwarrival: rooms built on activation after an arrival standing still: the \
arrival room first, then its near rooms in near-list order in the same frame, then the rooms near those in discovery \
order, one per 5 frames (D2R activation chain = 1.14d Dungeon.cpp, STATIC); near list = the \
level list (reverse creation order, creation by tile row then column: HYPOTHESIS) within a gap below 6 tiles on both \
axes, bubble-sorted by position; warp-linked rooms of other levels and rooms built later along a walk UNRESOLVED";

/// The near-room array of room `a` (near builder, STATIC): the level list (reverse creation order)
/// within a gap below 6 on both axes, the room itself included, then DRLGROOM_SortRoomListByPosition's bubble sort
/// with its exact swap test. `rects` in creation order.
pub(crate) fn near_sorted(rects: &[[i64; 4]], a: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..rects.len()).rev().filter(|&j| gap(rects[a], rects[j], 0) < 6 && gap(rects[a], rects[j], 1) < 6).collect();
    let n = v.len();
    for _ in (1..n).rev() {
        for i in 0..n.saturating_sub(1) {
            let (r1, r2) = (rects[v[i + 1]], rects[v[i]]);
            if r2[0] >= r1[0] + r1[2] || r2[1] >= r1[1] + r1[3] {
                v.swap(i, i + 1);
            }
        }
    }
    v
}

/// 1.14d / D2R near-room gap of two tile rects on one axis.
fn gap(a: [i64; 4], b: [i64; 4], axis: usize) -> i64 {
    let (ap, aw, bp, bw) = (a[axis], a[axis + 2], b[axis], b[axis + 2]);
    if ap >= bp { ap - bw - bp } else { bp - aw - ap }
}

/// The build order after an arrival at `arrival`. `rects` = every room of the level in creation
/// order. Returns (order, window): `order[..window]` = the arrival room and its near rooms (built in the arrival
/// frame), `order[window..]` = the second ring (list 2, one build per 5 frames). None when no room holds the tile.
pub fn arrival_order(rects: &[[i64; 4]], arrival: [i64; 2]) -> Option<(Vec<usize>, usize)> {
    let level: Vec<usize> = (0..rects.len()).rev().collect();
    let near = |a: usize| near_sorted(rects, a);
    let r = level.iter().copied().find(|&i| {
        let q = rects[i];
        arrival[0] >= q[0] && arrival[0] < q[0] + q[2] && arrival[1] >= q[1] && arrival[1] < q[1] + q[3]
    })?;
    let near_r = near(r);
    let mut order = vec![r];
    order.extend(near_r.iter().copied().filter(|&n| n != r));
    let window = order.len();
    // InitNearRooms(R, 2) puts near(R) on list 2; each AddRoomData(n) of the client loop then appends the rooms
    // near n that are not on a list yet; the background iterator builds the unbuilt ones in list order.
    let mut list2: Vec<usize> = near_r.clone();
    for &n in &near_r {
        if n == r {
            continue;
        }
        for m in near(n) {
            if !list2.contains(&m) {
                list2.push(m);
            }
        }
    }
    let ring: Vec<usize> = list2.into_iter().filter(|m| !order.contains(m)).collect();
    order.extend(ring);
    Some((order, window))
}

/// Runs the writer over a room's entries and reads back the record of each inside tile.
pub fn room_records<'r>(
    room: &WriterRoom,
    rules: &dyn Fn(&str) -> &'r [super::floors::MaskRule],
    roles: [u32; 3],
    listed: &[[i64; 2]],
) -> Result<Vec<([i64; 2], [u32; 4])>, String> {
    let floors: Vec<super::floors::WriterFloor> = room
        .entries
        .iter()
        .map(|e| super::floors::WriterFloor { tile: e.tile, style: e.style, sequence: e.sequence, rules: e.dt1.as_deref().map(rules).unwrap_or(&[]) })
        .collect();
    let recs = super::floors::write_room_masks(room.seed, &floors, roles).map_err(|e| e.0)?;
    let mut out: Vec<([i64; 2], [u32; 4])> = Vec::new();
    for (e, r) in room.entries.iter().zip(recs) {
        if !e.inside || out.iter().any(|(t, _)| *t == e.tile) {
            continue;
        }
        if r[0] != 0 || listed.contains(&e.tile) {
            out.push((e.tile, r));
        }
    }
    Ok(out)
}

/// The writer output of `room` at its room-local `tile` (an entry on its border row or column
/// included): the room writes its whole entry list into the writer's 18 x 18 grid, a later entry at the same tile
/// overwriting an earlier one. None when the room holds no entry there.
pub fn entry_record<'r>(
    room: &WriterRoom,
    tile: [i64; 2],
    rules: &dyn Fn(&str) -> &'r [super::floors::MaskRule],
    roles: [u32; 3],
) -> Result<Option<[u32; 4]>, String> {
    let Some(k) = room.entries.iter().rposition(|e| e.tile == tile) else { return Ok(None) };
    let floors: Vec<super::floors::WriterFloor> = room
        .entries
        .iter()
        .map(|e| super::floors::WriterFloor { tile: e.tile, style: e.style, sequence: e.sequence, rules: e.dt1.as_deref().map(rules).unwrap_or(&[]) })
        .collect();
    let recs = super::floors::write_room_masks(room.seed, &floors, roles).map_err(|e| e.0)?;
    Ok(Some(recs[k]))
}

fn entry(tile: [i64; 2], p: Option<&super::special_tiles::Candidate>, via: &'static str, inside: bool) -> WriterEntry {
    match p {
        Some(c) => WriterEntry {
            tile,
            style: c.tile.style as i64,
            sequence: c.tile.sequence as i64,
            dt1: Some(c.file.to_string()),
            via,
            inside,
            flags: 0,
        },
        None => WriterEntry { tile, style: 0, sequence: 0, dt1: None, via, inside, flags: 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_lit_warp_uses_only_linkable_slots_and_advances_for_weighted_floors() {
        use crate::generation::collision::Dt1Tile;

        let floor = |sequence, rarity| Dt1Tile {
            index: sequence as u32, kind: 0, style: 4, sequence, rarity, material_flags: 0, flags: [0; 25],
        };
        // The third floor key is missing. Even a positive-rarity fallback takes no tile draw.
        let fallback = Dt1Tile { kind: 10, style: 0, ..floor(0, 7) };
        let list = vec![("warp.dt1".to_string(), Arc::new(vec![floor(4, 1), floor(5, 0), floor(7, 2), fallback]))];
        let room = WarpRoom { slots: 0x10, wh: [8, 8] };
        let seed = Rng::init(3101);
        for orientation in [10, 11] {
            let run = |level, warps, room| {
                let pick = Pick { list: &list, idx: None, warps, room };
                let mut rng = seed.clone();
                let mut entries = vec![];
                let mut others = vec![];
                let result = build_cell(
                    pick, level, [3, 5], orientation, 0x8000_0401, true, false, &mut rng,
                    &mut |_, _, _| panic!("interior cell has no border"), &mut entries, &mut others,
                );
                assert!(others.is_empty());
                (result, entries, rng)
            };
            let mut quiet = [true; 8];
            quiet[0] = false; // Levels 18 and 133 both name lit warp 8 in slot 0.
            let lit = Some(quiet);
            for (level, warps, flags) in [
                (133, lit, None),
                (133, lit, Some(room)),
                (18, lit, Some(WarpRoom { slots: 0x20, ..room })),
                (2, Some([true; 8]), None),
            ] {
                let (result, entries, rng) = run(level, warps, flags);
                result.unwrap();
                assert!(entries.is_empty());
                assert_eq!(rng, seed);
            }
            // A missing scan elsewhere or an unknown level must still be reported.
            for (level, warps) in [(18, lit), (0, None)] {
                let (result, entries, rng) = run(level, warps, None);
                assert!(result.is_err());
                assert!(entries.is_empty());
                assert_eq!(rng, seed);
            }
            let (result, entries, rng) = run(18, lit, Some(room));
            result.unwrap();
            let mut expected = seed.clone();
            expected.step();
            expected.step();
            assert_eq!(rng, expected);
            assert_eq!(entries.len(), 4);
            for (i, (e, tile)) in entries.iter().zip([[2, 4], [3, 4], [2, 5], [3, 5]]).enumerate() {
                assert_eq!(e.tile, tile);
                assert_eq!(e.via, "warp-lit");
                assert!(e.inside && e.flags & 8 != 0);
                if i == 2 {
                    assert_eq!((e.dt1.as_deref(), e.style, e.sequence), (None, 0, 0));
                } else {
                    assert_eq!((e.dt1.as_deref(), e.style, e.sequence), (Some("warp.dt1"), 4, 4 + i as i64));
                }
            }
        }
    }

    #[test]
    fn off_switch_parses() {
        // Default on; only "0" turns it off (the variable is not set in unit tests).
        if std::env::var(FLOOR_WRITER_ENV).is_err() {
            assert!(enabled());
        }
    }

    #[test]
    fn fw_order_switch_parses() {
        assert_eq!(fw_order_for(None), FwOrder { order: true, roll: true });
        assert_eq!(fw_order_for(Some("0")), FwOrder::default());
        assert_eq!(fw_order_for(Some(" 1 ")), FwOrder { order: true, roll: true });
        assert_eq!(fw_order_for(Some("order")), FwOrder { order: true, roll: false });
        assert_eq!(fw_order_for(Some("roll")), FwOrder { order: false, roll: true });
        // Init-built presets: AutoMap towns except the three town-callback levels.
        assert!(init_built(1, true));
        assert!(init_built(75, true));
        assert!(!init_built(40, true) && !init_built(103, true) && !init_built(109, true));
        assert!(!init_built(2, false));
    }

    #[test]
    fn fw_merge_flags() {
        // Border cell (0x84 ORed in): bit 0 set; bits 14..16 = (cell >> 18 & 3) + 1 except for shadows.
        assert_eq!(add_flags(0, 0x84 | 2 << 18), 1 | 3 << 14);
        assert_eq!(add_flags(13, 0x84), 1);
        assert_eq!(add_flags(0, FILLER_CELL), 1 << 14);
        // The walk finds an entry whose field matches the cell, or a clear field; never orientation 4.
        assert!(border_finds(0, 1 << 14, 0));
        assert!(!border_finds(0, 1 << 14, 1 << 18));
        assert!(border_finds(13, 0, 0x0800_0000));
        assert!(!border_finds(5, 0, 0x0800_0000));
        assert!(!border_finds(4, 0, 0));
        // Merged to 3 from another orientation: 0xc008 -> field 3 needs cell bits 18..19 = 2 (field 1 | 3 = 3).
        assert!(border_finds(5, (1 << 14) | 0xc008, 2 << 18));
        assert!(!border_finds(5, (1 << 14) | 0xc008, 0));
    }

    #[test]
    fn fw_arrival_order() {
        assert_eq!(fw_arrival_for(Some(" 12, -3 ")), Some([12, -3]));
        assert_eq!(fw_arrival_for(Some("x")), None);
        assert_eq!(fw_arrival_for(None), None);
        // 5x5 grid of 8x8 rooms created row by row; arrival in the centre room.
        let rects: Vec<[i64; 4]> = (0..25).map(|i| [(i % 5) * 8, (i / 5) * 8, 8, 8]).collect();
        let (order, window) = arrival_order(&rects, [20, 20]).unwrap();
        assert_eq!(order[0], 12);
        assert_eq!(window, 9);
        assert_eq!(order.len(), 25);
        let mut w: Vec<usize> = order[..window].to_vec();
        w.sort();
        assert_eq!(w, vec![6, 7, 8, 11, 12, 13, 16, 17, 18]);
        let mut all = order.clone();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 25);
        assert_eq!(arrival_order(&rects, [100, 100]), None);
    }
}
