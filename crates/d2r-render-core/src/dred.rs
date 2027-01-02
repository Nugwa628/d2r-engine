//! Windows D3D12 Device Removed Extended Data (DRED) breadcrumbs for low-VRAM GPUs and post-hang diagnostics.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ON: AtomicBool = AtomicBool::new(false);

pub fn on() -> bool {
    ON.load(Relaxed)
}

const SMALL: u64 = 3 << 30;
// Below this threshold the adapter is integrated graphics sharing system memory.
const CARD: u64 = 900 << 20;
const REMEMBER_DAYS: u64 = 14;

pub fn default_dir() -> PathBuf {
    let base = std::env::var_os(d2r_assets::prepared::ENV_DIR)
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(d2r_assets::prepared::default_dir);
    base.join("card")
}

fn reason(dedicated: Option<u64>, hang: Option<u64>, now: u64) -> Option<String> {
    let days = hang.map(|at| now.saturating_sub(at) / 86_400).filter(|days| *days < REMEMBER_DAYS);
    match (days, dedicated) {
        (Some(days), _) => Some(format!("the graphics card stopped responding {days} days ago")),
        (None, Some(bytes)) if (CARD..SMALL).contains(&bytes) => Some(format!("a graphics card with {:.1} GiB", bytes as f64 / (1u64 << 30) as f64)),
        _ => None,
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("graphics-card-hung.txt")
}

fn last_hang(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(file(dir)).ok()?.split_whitespace().next()?.parse().ok()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn remember(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(file(dir), format!("{} (seconds since 1970) the graphics card stopped responding; until {REMEMBER_DAYS} days later the client records what the card does\n", now()));
}

// Must be called before the first D3D12 device is created.
pub fn arm(dir: &Path) -> Option<String> {
    #[cfg(feature = "gpu")]
    let dedicated = crate::vram_tracking::largest_dedicated();
    #[cfg(not(feature = "gpu"))]
    let dedicated = None;
    let why = reason(dedicated, last_hang(dir), now())?;
    Some(match dx::switch_on() {
        Ok(how) => {
            ON.store(true, Relaxed);
            format!("graphics card record: on, {how} ({why})")
        }
        Err(e) => format!("graphics card record: this Windows has none ({why}; {e})"),
    })
}

#[cfg(all(windows, feature = "map-display"))]
pub use dx::read;

#[derive(Default)]
struct List {
    queue: String,
    name: String,
    done: u32,
    count: u32,
    ops: Vec<i32>,
    names: Vec<(u32, String)>,
}

const RING: u32 = 65_536;
const AROUND: u32 = 6;
const BEGIN: i32 = 1;
const END: i32 = 2;

impl List {
    fn unfinished(&self) -> bool {
        self.done < self.count
    }

    fn op(&self, i: u32) -> i32 {
        self.ops.get((i % RING) as usize).copied().unwrap_or(-1)
    }

    fn text(&self, i: u32) -> String {
        let named = self.names.iter().find(|(at, _)| *at == i).map(|(_, name)| format!(" \"{name}\"")).unwrap_or_default();
        format!("{}{named}", op_name(self.op(i)))
    }

    fn open_passes(&self) -> Vec<String> {
        let mut open = Vec::new();
        for i in self.count.saturating_sub(RING)..self.done {
            match self.op(i) {
                BEGIN => open.push(self.names.iter().find(|(at, _)| *at == i).map_or_else(|| "a pass without a name".to_owned(), |(_, n)| n.clone())),
                END => drop(open.pop()),
                _ => {}
            }
        }
        open
    }

    fn line(&self) -> String {
        let head = format!("list \"{}\" on \"{}\": {} of {} steps done", self.name, self.queue, self.done, self.count);
        let first = self.count.saturating_sub(RING);
        if self.done == 0 {
            let step = if first == 0 { self.text(0) } else { "overwritten".to_owned() };
            return format!("{head}, not started; first {step}");
        }
        let open = self.open_passes();
        let mut passes = open.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>();
        if first > 0 {
            passes.insert(0, "unknown".to_owned());
        } else if passes.is_empty() {
            passes.push("no pass".to_owned());
        }
        let part = |r: std::ops::Range<u32>| {
            let mut steps = Vec::new();
            if r.start < first {
                steps.push("overwritten".to_owned());
            }
            steps.extend((r.start.max(first)..r.end).map(|i| self.text(i)));
            steps.join(", ")
        };
        format!(
            "{head}, inside {}; last done: {}; not done: {}",
            passes.join(" > "),
            part(self.done.saturating_sub(AROUND)..self.done),
            part(self.done..self.done.saturating_add(AROUND).min(self.count)),
        )
    }
}

fn lists_text(lists: &[List]) -> Vec<String> {
    const STARTED: usize = 12;
    const WAITING: usize = 3;
    let (started, waiting): (Vec<_>, Vec<_>) = lists.iter().filter(|l| l.unfinished()).partition(|l| l.done > 0);
    let mut out = vec![format!("{} command lists in the record: the card was inside {}, {} had not started", lists.len(), started.len(), waiting.len())];
    out.extend(started.iter().take(STARTED).map(|l| l.line()));
    out.extend(waiting.iter().take(WAITING).map(|l| l.line()));
    out
}

fn op_name(op: i32) -> String {
    const NAMES: [&str; 21] = [
        "marker", "begin", "end", "draw", "draw indexed", "execute indirect", "dispatch", "copy buffer", "copy texture", "copy resource", "copy tiles", "resolve", "clear target",
        "clear storage", "clear depth", "barrier", "bundle", "present", "resolve queries", "begin submission", "end submission",
    ];
    match op {
        26 => "write immediate".into(),
        45 => "barrier".into(),
        46 => "begin list".into(),
        _ => usize::try_from(op).ok().and_then(|i| NAMES.get(i)).map_or_else(|| format!("step {op}"), |n| (*n).into()),
    }
}

#[cfg(not(all(windows, feature = "map-display")))]
mod dx {
    pub fn switch_on() -> Result<&'static str, String> {
        Err("not Direct3D 12".into())
    }
}

#[cfg(all(windows, feature = "map-display"))]
mod dx {
    use super::List;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::{Interface, PCWSTR};

    pub fn switch_on() -> Result<&'static str, String> {
        let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
        // SAFETY: documented call before first device; interface only used here.
        unsafe { D3D12GetDebugInterface(&mut settings) }.map_err(|e| e.to_string())?;
        let settings = settings.ok_or("no interface")?;
        // SAFETY: plain setters of the DRED settings interface.
        unsafe {
            settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            if let Ok(s) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
                s.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
            Ok(match settings.cast::<ID3D12DeviceRemovedExtendedDataSettings2>() {
                Ok(s) => {
                    s.UseMarkersOnlyAutoBreadcrumbs(true);
                    "the start and end of each pass"
                }
                Err(_) => "each step",
            })
        }
    }

    unsafe fn wide(p: PCWSTR) -> String {
        if p.is_null() { "?".into() } else { unsafe { p.to_string() }.unwrap_or_else(|_| "?".into()) }
    }

    pub fn read(device: &ID3D12Device) -> Vec<String> {
        let data = match device.cast::<ID3D12DeviceRemovedExtendedData1>() {
            Ok(data) => data,
            Err(e) => return vec![format!("no record: {}", e)],
        };
        let mut out = Vec::new();
        // SAFETY: runtime owns returned chains for the device lifetime; pointers are checked and walks are bounded.
        unsafe {
            match data.GetAutoBreadcrumbsOutput1() {
                Ok(o) => {
                    let mut lists = Vec::new();
                    let mut node = o.pHeadAutoBreadcrumbNode;
                    while let Some(n) = node.as_ref().filter(|_| lists.len() < 4096) {
                        let count = n.BreadcrumbCount;
                        let slice = |len: u32| if n.pCommandHistory.is_null() { &[][..] } else { std::slice::from_raw_parts(n.pCommandHistory, len as usize) };
                        let names = if n.pBreadcrumbContexts.is_null() { &[][..] } else { std::slice::from_raw_parts(n.pBreadcrumbContexts, n.BreadcrumbContextsCount as usize) };
                        lists.push(List {
                            queue: wide(n.pCommandQueueDebugNameW),
                            name: wide(n.pCommandListDebugNameW),
                            done: n.pLastBreadcrumbValue.as_ref().map_or(0, |v| std::ptr::read_volatile(v)).min(count),
                            count,
                            ops: slice(count.min(super::RING)).iter().map(|op| op.0).collect(),
                            names: names.iter().map(|c| (c.BreadcrumbIndex, wide(c.pContextString))).collect(),
                        });
                        node = n.pNext;
                    }
                    out.extend(super::lists_text(&lists));
                }
                Err(e) => out.push(format!("no command lists: {}", e)),
            }
            match data.GetPageFaultAllocationOutput1() {
                Ok(o) if o.PageFaultVA == 0 => out.push("no bad address reported".into()),
                Ok(o) => {
                    out.push(format!("bad address 0x{:X}", o.PageFaultVA));
                    for (what, mut node) in [("in use there", o.pHeadExistingAllocationNode), ("freed there lately", o.pHeadRecentFreedAllocationNode)] {
                        let mut names = Vec::new();
                        while let Some(n) = node.as_ref().filter(|_| names.len() < 12) {
                            names.push(format!("\"{}\" (type {})", wide(n.ObjectNameW), n.AllocationType.0));
                            node = n.pNext;
                        }
                        out.push(format!("{what}: {}", if names.is_empty() { "nothing".into() } else { names.join(", ") }));
                    }
                }
                Err(e) => out.push(format!("no address record: {}", e)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1 << 30;
    const DAY: u64 = 86_400;

    #[test]
    fn only_small_cards_and_recent_hangs_are_recorded() {
        let now = 1_000 * DAY;
        assert!(reason(Some(2 * GIB), None, now).is_some());
        for healthy in [Some(3 * GIB), Some(4 * GIB), Some(24 * GIB), Some(128 << 20), None] {
            assert_eq!(reason(healthy, None, now), None, "{healthy:?}");
        }
        assert!(reason(Some(24 * GIB), Some(now - 3 * DAY), now).unwrap().contains("3 days ago"));
        assert_eq!(reason(Some(24 * GIB), Some(now - REMEMBER_DAYS * DAY), now), None);
        assert!(reason(None, Some(now + DAY), now).is_some());
    }

    #[test]
    fn hang_timestamp_is_remembered_in_a_file() {
        let dir = std::env::temp_dir().join(format!("d2r-card-hung-{}", std::process::id()));
        assert_eq!(last_hang(&dir), None);
        remember(&dir);
        assert!(now().abs_diff(last_hang(&dir).unwrap()) < 60);
        std::fs::write(file(&dir), "not a number").unwrap();
        assert_eq!(last_hang(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn list(done: u32, ops: &[i32], names: &[(u32, &str)]) -> List {
        List { queue: "q".into(), name: "l".into(), done, count: ops.len() as u32, ops: ops.to_vec(), names: names.iter().map(|(i, n)| (*i, n.to_string())).collect() }
    }

    #[test]
    fn report_names_the_pass_the_card_was_in() {
        let ops = [1, 4, 2, 1, 4, 4, 2];
        let names = [(0, "shadow"), (3, "world")];
        assert_eq!(
            list(4, &ops, &names).line(),
            "list \"l\" on \"q\": 4 of 7 steps done, inside \"world\"; last done: begin \"shadow\", draw indexed, end, begin \"world\"; not done: draw indexed, draw indexed, end"
        );
        assert!(list(3, &ops, &names).line().contains("inside no pass"));
        assert!(list(0, &ops, &names).line().contains("not started; first begin \"shadow\""));
        assert!(list(1, &ops, &[]).line().contains("inside \"a pass without a name\""));
        let text = lists_text(&[list(7, &ops, &names), list(4, &ops, &names), list(0, &ops, &names)]);
        assert_eq!(text.len(), 3);
        assert_eq!(text[0], "3 command lists in the record: the card was inside 1, 1 had not started");
    }

    #[test]
    fn wrapped_windows_only_show_retained_steps() {
        let mut l = List { count: RING, ops: vec![3; RING as usize], ..List::default() };
        l.ops[0] = BEGIN;
        assert!(l.line().ends_with("not started; first begin"));

        l.count += 10;
        l.ops[10] = 4;
        l.names = vec![(RING, "late".into())];
        assert!(l.line().ends_with("not started; first overwritten"));
        l.done = 4;
        assert!(l.line().ends_with("inside unknown; last done: overwritten; not done: overwritten"));
        l.done = 9;
        assert!(l.line().ends_with("last done: overwritten; not done: overwritten, draw indexed, draw, draw, draw, draw"));
        l.done = 10;
        assert!(l.line().ends_with("last done: overwritten; not done: draw indexed, draw, draw, draw, draw, draw"));
        l.done = 11;
        assert!(l.line().contains("last done: overwritten, draw indexed;"));
        l.done = RING + 4;
        assert!(l.line().contains("inside unknown > \"late\"; last done: draw, draw, begin \"late\", draw, draw, draw;"));
    }

    #[test]
    fn wrapped_window_stops_at_max_count() {
        let l = List { count: u32::MAX, done: u32::MAX - 1, ops: vec![3; RING as usize], ..List::default() };
        assert!(l.line().ends_with("not done: draw"));
    }

    #[test]
    fn list_longer_than_ring_keeps_its_end() {
        let count = RING + 10;
        let mut ops = vec![4; RING as usize];
        ops[2] = 1;
        let l = List { done: RING + 4, count, ops, names: vec![(RING + 2, "late".into())], ..List::default() };
        assert_eq!(l.open_passes(), ["late"]);
        assert!(l.line().ends_with("not done: draw indexed, draw indexed, draw indexed, draw indexed, draw indexed, draw indexed"));
        assert_eq!(op_name(-1), "step -1");
        assert_eq!(op_name(99), "step 99");
        assert_eq!(op_name(20), "end submission");
    }
}
