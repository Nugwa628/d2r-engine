//! Engine side of the DRLG snapshot dump: canonical schema v1 JSONL, one line per (level, seed, diff).
//!
//! Usage: drlg_snapshot [--game-dir DIR] [--mods-dir DIR] [--data-profile d2r34-vanilla|d2r34-extended]
//!                      [--levels list|all|1,2,0x08,10..12] [--seeds A..B|N] [--diff A..B|N]
//! Env defaults: `D2R_GAME` (game dir), `D2R_MOD_DIR` (mods dir), `D2R_GAME_FILES` (game-files cache; else a temp folder).
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use d2r_map::generation::seed_pairing::UserSeed;
use d2r_map::generation::seed_world::{PlanOptions, SeedGenerator, SeedPlan, SeedWorldError};
use d2r_map::generation::window_packets::RingOutputs;
use d2r_map::generation::window_producer::{EngineConfig, ProducerError, ProducerInputs, TerrainCompute, WindowEngine};
use d2r_map::generation::world::WorldConfig;

const TOWNS: [i32; 5] = [1, 40, 75, 103, 109];
const TILES_PREFIX: &str = "data/global/tiles/";
const WALK_BLOCK_MASK: u8 = 0x09;
const NO_ROOM: u8 = 2;
const WAYPOINT_BITS: u32 = 0x30000;
const OUTDOORS_FLAG: u32 = 0x80000;
const UNPOPULATED_FLAG: u32 = 0x800000;
const CHILD_ENV: &str = "DRLG_SNAPSHOT_CHILD";
const PROFILES: [&str; 2] = ["d2r34-vanilla", "d2r34-extended"];

#[derive(Debug, PartialEq)]
enum LevelSel {
    List,
    All,
    Ids(Vec<i32>),
}

#[derive(Debug, PartialEq)]
struct Args {
    game_dir: Option<PathBuf>,
    mods_dir: Option<PathBuf>,
    profile: Option<String>,
    levels: LevelSel,
    seeds: (u32, u32),
    diffs: (u8, u8),
}

fn parse_int(text: &str) -> Result<i64, String> {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => i64::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.map_err(|_| format!("not a number: {text:?}"))
}

fn parse_range(text: &str) -> Result<(i64, i64), String> {
    let (a, b) = match text.split_once("..") {
        Some((a, b)) => (parse_int(a)?, parse_int(b)?),
        None => {
            let n = parse_int(text)?;
            (n, n)
        }
    };
    if a > b {
        return Err(format!("empty range {text:?}"));
    }
    Ok((a, b))
}

fn parse_levels(text: &str) -> Result<LevelSel, String> {
    match text {
        "list" => return Ok(LevelSel::List),
        "all" => return Ok(LevelSel::All),
        _ => {}
    }
    let mut ids = Vec::new();
    for part in text.split(',').filter(|part| !part.trim().is_empty()) {
        let (a, b) = parse_range(part)?;
        if a < 0 || b > i64::from(i32::MAX) {
            return Err(format!("level out of range: {part:?}"));
        }
        ids.extend(a as i32..=b as i32);
    }
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err("--levels names no level".into());
    }
    Ok(LevelSel::Ids(ids))
}

fn parse_profile(text: &str) -> Result<String, String> {
    let text = text.trim();
    PROFILES.contains(&text).then(|| text.to_owned()).ok_or_else(|| format!("unknown data profile {text:?}"))
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args { game_dir: None, mods_dir: None, profile: None, levels: LevelSel::All, seeds: (1, 1), diffs: (0, 0) };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((key, value)) => (key, Some(value.to_owned())),
            None => (arg.as_str(), None),
        };
        let mut value = || inline.clone().or_else(|| it.next().cloned()).ok_or_else(|| format!("{key} needs a value"));
        match key {
            "--game-dir" => out.game_dir = Some(value()?.into()),
            "--mods-dir" => out.mods_dir = Some(value()?.into()),
            "--data-profile" => out.profile = Some(parse_profile(&value()?)?),
            "--levels" => out.levels = parse_levels(&value()?)?,
            "--seeds" => {
                let (a, b) = parse_range(&value()?)?;
                if a < 0 || b > i64::from(u32::MAX) {
                    return Err("--seeds out of u32 range".into());
                }
                out.seeds = (a as u32, b as u32);
            }
            "--diff" => {
                let (a, b) = parse_range(&value()?)?;
                if a < 0 || b > 2 {
                    return Err("--diff must be within 0..=2".into());
                }
                out.diffs = (a as u8, b as u8);
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(out)
}

fn json_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[derive(Clone, Copy)]
struct Fnv1a64(u64);

impl Fnv1a64 {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
    }

    fn hex(self) -> String {
        format!("{:016x}", self.0)
    }
}

/// The schema's collision byte: 2 uncovered, 0 walkable (known, `flags & 9 == 0`), else 1 blocked.
fn cell_byte(covered: bool, known: bool, flags: u8) -> u8 {
    match (covered, known && flags & WALK_BLOCK_MASK == 0) {
        (false, _) => NO_ROOM,
        (true, true) => 0,
        (true, false) => 1,
    }
}

/// FNV-1a 64 over every subtile of `rect` (rows ascending, columns ascending); `cell(x, y)` is level-local.
fn collision_hash(rect: [i32; 4], cell: impl Fn(usize, usize) -> u8) -> (String, usize, usize) {
    let (width, height) = ((rect[2] * 5).max(0) as usize, (rect[3] * 5).max(0) as usize);
    let (mut hash, mut walkable) = (Fnv1a64::new(), 0);
    for y in 0..height {
        for x in 0..width {
            let byte = cell(x, y);
            walkable += usize::from(byte == 0);
            hash.update(&[byte]);
        }
    }
    (hash.hex(), walkable, width * height)
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RoomOut {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    def: Option<i32>,
    ds1: Option<String>,
    variant: Option<usize>,
    flags: u32,
}

impl RoomOut {
    fn json(&self) -> String {
        let def = self.def.map_or("null".into(), |v| v.to_string());
        let ds1 = self.ds1.as_deref().map_or("null".into(), json_str);
        let variant = self.variant.map_or("null".into(), |v| v.to_string());
        format!(
            "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"flags\":{},\"preset_def\":{def},\"ds1\":{ds1},\"variant\":{variant}}}",
            self.x, self.y, self.w, self.h, self.flags
        )
    }
}

/// `data/global/tiles/...` lower case with `/` separators.
fn ds1_path(raw: &str) -> String {
    let path = raw.replace('\\', "/").to_ascii_lowercase();
    if path.starts_with(TILES_PREFIX) { path } else { format!("{TILES_PREFIX}{path}") }
}

/// `Vis[k]` of the lowest set exit slot with a linked level; -1 when only the waypoint bits apply (engine `Vis` 0 = none).
fn warp_dest(flags: u32, vis: &[i32; 8]) -> i32 {
    (0..8).find(|&k| flags & (0x10 << k) != 0 && vis[k] > 0).map_or(-1, |k| vis[k])
}

/// Room flags a preset row (`lvlprest.txt` `Outdoors`, `Populate`) puts on every room it spawns.
fn preset_flags(outdoors: i32, populate: i32) -> u32 {
    (if outdoors != 0 { OUTDOORS_FLAG } else { 0 }) | (if populate == 0 { UNPOPULATED_FLAG } else { 0 })
}

/// Level-local subtile coverage of the rooms (`rect` is the level rect, rooms are act tiles).
fn room_coverage(rect: [i32; 4], rooms: &[RoomOut]) -> Vec<bool> {
    let (width, height) = ((rect[2] * 5).max(0) as usize, (rect[3] * 5).max(0) as usize);
    let mut covered = vec![false; width * height];
    for room in rooms {
        let (x0, y0) = (((room.x - rect[0]) * 5).max(0) as usize, ((room.y - rect[1]) * 5).max(0) as usize);
        let (x1, y1) = ((((room.x + room.w - rect[0]) * 5).max(0) as usize).min(width), (((room.y + room.h - rect[1]) * 5).max(0) as usize).min(height));
        for y in y0..y1 {
            covered[y * width + x0.min(x1)..y * width + x1].fill(true);
        }
    }
    covered
}

fn failure_line(level: i32, seed: u32, diff: u8, status: &str, error: &str) -> String {
    let error = error.lines().collect::<Vec<_>>().join(" | ");
    format!("{{\"level\":{level},\"seed\":{seed},\"diff\":{diff},\"status\":\"{status}\",\"error\":{}}}", json_str(&error))
}

#[derive(Debug, PartialEq)]
enum Gen {
    Town,
    Outdoor,
    Maze,
    Preset,
    None,
}

impl Gen {
    fn name(&self) -> &'static str {
        match self {
            Gen::Town => "town",
            Gen::Outdoor => "outdoor",
            Gen::Maze => "maze",
            Gen::Preset => "preset",
            Gen::None => "none",
        }
    }
}

fn classify(level: i32, drlg_type: i32) -> Gen {
    match drlg_type {
        _ if TOWNS.contains(&level) => Gen::Town,
        3 => Gen::Outdoor,
        1 => Gen::Maze,
        2 => Gen::Preset,
        _ => Gen::None,
    }
}

/// The collision gate reads only the piece layout; any terrain compute request is a bug here.
struct NoCompute;

impl TerrainCompute for NoCompute {
    fn compute(&self, _packet: &[u8]) -> Result<RingOutputs, ProducerError> {
        Err(ProducerError::Unresolved("terrain compute is not part of the snapshot dump".into()))
    }

    fn label(&self) -> String {
        "none".into()
    }
}

struct Producer {
    root: PathBuf,
    generator: SeedGenerator,
    inputs: ProducerInputs,
}

enum SnapError {
    Skipped(String),
    Failed(String),
}

impl From<SeedWorldError> for SnapError {
    fn from(error: SeedWorldError) -> Self {
        match error {
            SeedWorldError::NotGenerated { .. } | SeedWorldError::NotPlaced { .. } => Self::Skipped(error.to_string()),
            other => Self::Failed(other.to_string()),
        }
    }
}

fn snapshot(p: &mut Producer, level: i32, seed: u32, diff: u8, drlg_type: i32, generator: &str) -> Result<String, SnapError> {
    let user = UserSeed::CommandLine(seed);
    let plan: SeedPlan = p.generator.level_plan(user, usize::from(diff), level, &PlanOptions::default())?;
    let layout = &plan.layout;
    let warps = p.generator.act1_level_warps(user, usize::from(diff), layout)?;
    if warps.rooms.len() != layout.rooms.len() {
        return Err(SnapError::Failed(format!("{} warp rooms for {} rooms", warps.rooms.len(), layout.rooms.len())));
    }
    let mut rooms = Vec::with_capacity(layout.rooms.len());
    for (room, warp_room) in layout.rooms.iter().zip(&warps.rooms) {
        let preset = room.piece.map(|k| &layout.pieces[k]);
        rooms.push(RoomOut {
            x: warp_room.rect[0],
            y: warp_room.rect[1],
            w: warp_room.rect[2],
            h: warp_room.rect[3],
            def: preset.map(|piece| piece.def),
            ds1: preset.map(|piece| ds1_path(&piece.ds1)),
            variant: preset.map(|piece| piece.file as usize),
            flags: room.flags | warp_room.flags | preset.and_then(|piece| p.generator.tables().prest.get(&piece.def)).map_or(0, |row| preset_flags(row.outdoors, row.populate)),
        });
    }
    let mut warp_list: Vec<(i32, i32, i32)> = warps
        .points
        .iter()
        .map(|point| {
            let flags = warps.rooms[point.room].flags;
            (point.subtile[0], point.subtile[1], warp_dest(flags, &layout.vis))
        })
        .collect();
    rooms.sort();
    warp_list.sort();
    let rect = layout.rect;
    let inputs = p.inputs.clone().with_plan(plan.plan.clone()).map_err(|e| SnapError::Failed(format!("collision plan: {e}")))?;
    let engine = WindowEngine::new(inputs, EngineConfig::default());
    let gate = engine.piece_gate(0).map_err(|e| SnapError::Failed(format!("collision gate: {e}")))?;
    let (gw, gh) = (gate.width as usize, gate.height as usize);
    let covered = room_coverage(rect, &rooms);
    let width = (rect[2] * 5).max(0) as usize;
    let gate_cell = |x: usize, y: usize| (x < gw && y < gh).then(|| (gate.known[y * gw + x] != 0, gate.flags[y * gw + x]));
    let (hash, walkable, cells) = collision_hash(rect, |x, y| {
        let (known, flags) = gate_cell(x, y).unwrap_or((false, 0));
        cell_byte(covered[y * width + x], known, flags)
    });
    let unknown = covered.iter().enumerate().filter(|&(at, &cov)| cov && !gate_cell(at % width, at / width).is_some_and(|(known, _)| known)).count();
    let rooms_json: Vec<String> = rooms.iter().map(RoomOut::json).collect();
    let warps_json: Vec<String> = warp_list.iter().map(|(x, y, dest)| format!("{{\"x\":{x},\"y\":{y},\"dest\":{dest}}}")).collect();
    let [x, y, w, h] = rect;
    Ok(format!(
        "{{\"level\":{level},\"seed\":{seed},\"diff\":{diff},\"status\":\"ok\",\"rect\":[{x},{y},{w},{h}],\"drlg_type\":{drlg_type},\
         \"rooms\":[{}],\"warps\":[{}],\"collision_fnv1a64\":\"{hash}\",\"x_walkable\":{walkable},\"x_cells\":{cells},\
         \"x_covered\":{},\"x_unknown\":{unknown},\"x_generator\":{}}}",
        rooms_json.join(","),
        warps_json.join(","),
        covered.iter().filter(|&&cov| cov).count(),
        json_str(generator),
    ))
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

struct Out(io::BufWriter<io::Stdout>);

impl Out {
    fn line(&mut self, text: &str) -> Result<(), String> {
        writeln!(self.0, "{text}").and_then(|()| self.0.flush()).map_err(|error| {
            if error.kind() == io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
            format!("cannot write stdout: {error}")
        })
    }
}

fn mount_mod(dir: &Path) -> Result<(), String> {
    let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let roots = d2_mod::resolve_asset_overlays([(dir, &manifest)]).map_err(|e| format!("{}: {e}", dir.display()))?;
    let files = d2r_assets::gamefiles::active().ok_or("game files are not active")?;
    files.mount_overlays(&roots).map_err(|e| e.0)?;
    eprintln!("mod overlay: {} roots mounted from {}", roots.len(), dir.display());
    Ok(())
}

fn open_producer(args: &Args) -> Result<Producer, String> {
    // Set before any thread starts: the asset layer reads these once at init.
    if let Some(dir) = &args.game_dir {
        unsafe { std::env::set_var("D2R_GAME", dir) };
    }
    if std::env::var_os(d2r_assets::gamefiles::ENV).is_none_or(|v| v.is_empty()) {
        unsafe { std::env::set_var(d2r_assets::gamefiles::ENV, std::env::temp_dir().join("drlg_snapshot_cache")) };
    }
    d2r_assets::gamefiles::init_from_env().map_err(|e| format!("cannot open game data: {}", e.0))?;
    let mods_dir = args.mods_dir.clone().or_else(|| std::env::var_os("D2R_MOD_DIR").filter(|v| !v.is_empty()).map(PathBuf::from));
    if let Some(dir) = &mods_dir {
        mount_mod(dir)?;
    }
    if let Some(profile) = &args.profile {
        eprintln!("data profile: {profile}");
    }
    let root = PathBuf::from(std::env::var("D2R_WINDOW_FIXTURE_ROOT").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../..").into()));
    let generator = SeedGenerator::open(&root).map_err(|e| format!("cannot load generator tables: {e}"))?;
    let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoCompute)).map_err(|e| format!("collision inputs: {e}"))?;
    Ok(Producer { root, generator, inputs })
}

fn run() -> Result<(), String> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = parse_args(&argv).map_err(|error| {
        format!("usage: drlg_snapshot [--game-dir DIR] [--mods-dir DIR] [--data-profile P] [--levels list|all|1,2,3] [--seeds A..B] [--diff A..B]\n{error}")
    })?;
    let mut producer = open_producer(&args).map_err(|e| format!("error: {e}"))?;
    eprintln!("tables root: {}", producer.root.display());
    let rows: BTreeMap<i32, (i32, i32)> =
        producer.generator.tables().levels.values().filter(|row| row.id > 0).map(|row| (row.id, (row.drlg, row.act))).collect();
    let levels: Vec<i32> = match &args.levels {
        LevelSel::List | LevelSel::All => rows.keys().copied().collect(),
        LevelSel::Ids(ids) => ids.clone(),
    };
    let mut out = Out(io::BufWriter::new(io::stdout()));
    if args.levels == LevelSel::List {
        for level in levels {
            let (drlg_type, _) = rows[&level];
            out.line(&format!("{{\"level\":{level},\"drlg_type\":{drlg_type},\"generator\":{}}}", json_str(classify(level, drlg_type).name())))?;
        }
        return Ok(());
    }
    for level in levels {
        let Some(&(drlg_type, _)) = rows.get(&level) else {
            for seed in args.seeds.0..=args.seeds.1 {
                for diff in args.diffs.0..=args.diffs.1 {
                    out.line(&failure_line(level, seed, diff, "error", "level is not in levels.txt"))?;
                }
            }
            continue;
        };
        let kind = classify(level, drlg_type);
        for seed in args.seeds.0..=args.seeds.1 {
            for diff in args.diffs.0..=args.diffs.1 {
                let line = match kind {
                    Gen::Town => failure_line(level, seed, diff, "skipped", "town level, not generated by the level generators"),
                    Gen::None => failure_line(level, seed, diff, "skipped", &format!("DrlgType {drlg_type} has no generator")),
                    _ => match catch_unwind(AssertUnwindSafe(|| snapshot(&mut producer, level, seed, diff, drlg_type, kind.name()))) {
                        Ok(Ok(line)) => line,
                        Ok(Err(SnapError::Skipped(why))) => failure_line(level, seed, diff, "skipped", &why),
                        Ok(Err(SnapError::Failed(why))) => failure_line(level, seed, diff, "error", &why),
                        Err(payload) => failure_line(level, seed, diff, "error", &format!("panic: {}", panic_text(&*payload))),
                    },
                };
                out.line(&line)?;
            }
        }
    }
    Ok(())
}

/// Engine code prints progress lines to stdout; the parent keeps only snapshot lines there and sends the rest to stderr.
fn relay() -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find own executable: {e}"))?;
    let mut child = Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(CHILD_ENV, "1")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start the dump: {e}"))?;
    let mut out = Out(io::BufWriter::new(io::stdout()));
    for line in io::BufReader::new(child.stdout.take().ok_or("no child stdout")?).lines() {
        let line = line.map_err(|e| format!("cannot read the dump: {e}"))?;
        if is_snapshot_line(&line) { out.line(&line)? } else { eprintln!("{line}") }
    }
    Ok(child.wait().map_err(|e| format!("cannot wait for the dump: {e}"))?.code().unwrap_or(1))
}

fn is_snapshot_line(line: &str) -> bool {
    line.starts_with("{\"level\":")
}

fn main() {
    let result = if std::env::var_os(CHILD_ENV).is_some() { run().map(|()| 0) } else { relay() };
    match result {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn room(x: i32, def: Option<i32>, ds1: Option<&str>, variant: Option<usize>, flags: u32) -> RoomOut {
        RoomOut { x, y: 0, w: 8, h: 8, def, ds1: ds1.map(str::to_owned), variant, flags }
    }

    #[test]
    fn json_escapes_quotes_backslashes_and_controls() {
        assert_eq!(json_str("a\"b\\c\n\t\u{1}é"), "\"a\\\"b\\\\c\\n\\t\\u0001é\"");
    }

    #[test]
    fn fnv1a64_matches_the_reference_vectors() {
        let hash = |bytes: &[u8]| {
            let mut h = Fnv1a64::new();
            h.update(bytes);
            h.hex()
        };
        assert_eq!(hash(b""), "cbf29ce484222325");
        assert_eq!(hash(b"a"), "af63dc4c8601ec8c");
        assert_eq!(hash(b"foobar"), "85944171f73967e8");
    }

    #[test]
    fn collision_bytes_are_uncovered_walkable_or_blocked() {
        let bytes = [(false, true, 0), (false, false, 9), (true, true, 0), (true, true, 0x08), (true, true, 0x01), (true, true, 0x06), (true, false, 0)];
        assert_eq!(bytes.map(|(covered, known, flags)| cell_byte(covered, known, flags)), [2, 2, 0, 1, 1, 0, 1]);
    }

    #[test]
    fn collision_hash_walks_rows_then_columns_over_the_rect() {
        // One tile is 5x5 subtiles: the first two cells of row 0 are walkable.
        let (hash, walkable, cells) = collision_hash([7, 9, 1, 1], |x, y| u8::from(y > 0 || x > 1));
        let mut expected = Fnv1a64::new();
        let bytes: Vec<u8> = (0..25).map(|i| u8::from(i / 5 > 0 || i % 5 > 1)).collect();
        expected.update(&bytes);
        assert_eq!((hash, walkable, cells), (expected.hex(), 2, 25));
        let (empty, _, none) = collision_hash([0, 0, 0, 0], |_, _| 0);
        assert_eq!((empty.as_str(), none), ("cbf29ce484222325", 0));
    }

    #[test]
    fn rooms_sort_by_position_then_preset_with_null_first() {
        let mut rooms = vec![
            room(8, None, None, None, 0),
            room(0, Some(2), Some("b"), Some(0), 0),
            room(0, Some(1), Some("z"), Some(1), 0),
            room(0, None, None, None, 0),
            room(0, Some(1), Some("a"), Some(1), 16),
            room(0, Some(1), Some("a"), Some(1), 0),
        ];
        rooms.sort();
        let order: Vec<_> = rooms.iter().map(|r| (r.x, r.def, r.ds1.clone(), r.flags)).collect();
        assert_eq!(
            order,
            [
                (0, None, None, 0),
                (0, Some(1), Some("a".into()), 0),
                (0, Some(1), Some("a".into()), 16),
                (0, Some(1), Some("z".into()), 0),
                (0, Some(2), Some("b".into()), 0),
                (8, None, None, 0),
            ]
        );
        assert_eq!(rooms[1].json(), "{\"x\":0,\"y\":0,\"w\":8,\"h\":8,\"flags\":0,\"preset_def\":1,\"ds1\":\"a\",\"variant\":1}");
        assert_eq!(rooms[0].json(), "{\"x\":0,\"y\":0,\"w\":8,\"h\":8,\"flags\":0,\"preset_def\":null,\"ds1\":null,\"variant\":null}");
    }

    #[test]
    fn warps_use_the_room_centre_and_the_lowest_linked_slot() {
        let vis = [0, 7, 0, 9, 0, 0, 0, 0];
        assert_eq!(warp_dest(0x10 | 0x20 | 0x80, &vis), 7);
        assert_eq!(warp_dest(0x10 | 0x80, &vis), 9);
        assert_eq!(warp_dest(WAYPOINT_BITS, &vis), -1);
        let mut warps = vec![(5, 2, 1), (5, 1, 9), (0, 9, 3), (5, 1, -1), (5, 1, -1)];
        warps.sort();
        assert_eq!(warps, [(0, 9, 3), (5, 1, -1), (5, 1, -1), (5, 1, 9), (5, 2, 1)]);
    }

    #[test]
    fn preset_rows_flag_outdoor_and_unpopulated_rooms() {
        assert_eq!(preset_flags(0, 1), 0);
        assert_eq!(preset_flags(1, 1), 0x80000);
        assert_eq!(preset_flags(0, 0), 0x800000);
        assert_eq!(preset_flags(2, 0), 0x880000);
    }

    #[test]
    fn ds1_paths_are_lower_case_slashed_and_prefixed() {
        assert_eq!(ds1_path("Act1\\Outdoors\\Ex.DS1"), "data/global/tiles/act1/outdoors/ex.ds1");
        assert_eq!(ds1_path("data/global/tiles/act1/a.ds1"), "data/global/tiles/act1/a.ds1");
    }

    #[test]
    fn cli_parses_ranges_lists_and_defaults() {
        let args = parse_args(&strings(&["--levels", "2,0x08,10..12", "--seeds=3..5", "--diff", "1", "--data-profile", "d2r34-extended"])).unwrap();
        assert_eq!(args.levels, LevelSel::Ids(vec![2, 8, 10, 11, 12]));
        assert_eq!((args.seeds, args.diffs, args.profile.as_deref()), ((3, 5), (1, 1), Some("d2r34-extended")));
        let defaults = parse_args(&[]).unwrap();
        assert_eq!((defaults.levels, defaults.seeds, defaults.diffs), (LevelSel::All, (1, 1), (0, 0)));
        assert_eq!(parse_args(&strings(&["--levels", "list"])).unwrap().levels, LevelSel::List);
        let dirs = parse_args(&strings(&["--game-dir=/g", "--mods-dir", "/m"])).unwrap();
        assert_eq!((dirs.game_dir, dirs.mods_dir), (Some("/g".into()), Some("/m".into())));
    }

    #[test]
    fn cli_rejects_bad_input() {
        for bad in [
            &["--diff", "3"][..],
            &["--seeds", "5..2"],
            &["--levels", ""],
            &["--seeds", "-1"],
            &["--data-profile", "legacy-114d"],
            &["--bogus"],
            &["--game-dir"],
        ] {
            assert!(parse_args(&strings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn levels_classify_by_town_then_drlg_type() {
        assert_eq!(classify(1, 3), Gen::Town);
        assert_eq!(classify(2, 3), Gen::Outdoor);
        assert_eq!(classify(8, 1), Gen::Maze);
        assert_eq!(classify(0x6b, 2), Gen::Preset);
        assert_eq!(classify(0x300, 0), Gen::None);
    }

    #[test]
    fn only_snapshot_lines_pass_to_stdout() {
        assert!(is_snapshot_line("{\"level\":2,\"seed\":1}"));
        assert!(!is_snapshot_line("terrain ring: 2304x2304 texels"));
    }

    #[test]
    fn failure_lines_are_one_line_json() {
        assert_eq!(
            failure_line(3, 1, 0, "error", "a\nb \"c\""),
            "{\"level\":3,\"seed\":1,\"diff\":0,\"status\":\"error\",\"error\":\"a | b \\\"c\\\"\"}"
        );
    }
}
