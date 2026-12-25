use std::collections::{BTreeMap, HashMap};
use std::f32::consts::TAU;
use std::time::Instant;

use crate::world_frame::unit_overlay::{table_rows, OverlayPose, StagedOverlayOwner, StagedOverlays};

/// One active classic unit overlay submitted to `LegacyWorldView::render_and_present`.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyOverlayInput {
    pub overlay_id: u32,
    pub world_x: f32,
    pub world_y: f32,
    pub elapsed_secs: f32,
    pub looping: bool,
    pub dir64: u8,
}

impl Default for LegacyOverlayInput {
    fn default() -> Self {
        Self {
            overlay_id: 0,
            world_x: 0.0,
            world_y: 0.0,
            elapsed_secs: 0.0,
            looping: false,
            dir64: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum OwnerKey {
    Local(u32),
    Other { id: u32, generation: u32 },
    Monster { id: u32, spawn: u32 },
}

impl From<StagedOverlayOwner> for OwnerKey {
    fn from(owner: StagedOverlayOwner) -> Self {
        match owner {
            StagedOverlayOwner::Local(id) => Self::Local(id),
            StagedOverlayOwner::Other { id, generation } => Self::Other { id, generation },
            StagedOverlayOwner::Monster { id, spawn } => Self::Monster { id, spawn },
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveOverlay {
    overlay_id: u32,
    world_x: f32,
    world_y: f32,
    dir64: u8,
    started_at: Instant,
    looping: bool,
}

/// Bridges `d2r-client`'s `OverlaySlots::render_overlays` into classic 2D `LegacyOverlayInput`s.
pub struct LegacyOverlayTracker {
    poses: HashMap<OwnerKey, ([f32; 2], u8)>,
    active: BTreeMap<u64, ActiveOverlay>,
    durations: HashMap<u32, f32>,
    default_oneshot_duration_s: f32,
    next_serial: u64,
    clock: Instant,
}

impl Default for LegacyOverlayTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl LegacyOverlayTracker {
    pub fn new() -> Self {
        Self {
            poses: HashMap::new(),
            active: BTreeMap::new(),
            durations: HashMap::new(),
            default_oneshot_duration_s: 1.2,
            next_serial: 1,
            clock: Instant::now(),
        }
    }

    pub fn set_now(&mut self, now: Instant) {
        self.clock = now;
        self.prune_expired(now);
    }

    pub fn set_default_oneshot_duration(&mut self, duration_s: f32) {
        if duration_s.is_finite() && duration_s > 0.0 {
            self.default_oneshot_duration_s = duration_s;
        }
    }

    pub fn set_overlay_duration(&mut self, overlay_id: u32, duration_s: f32) {
        if duration_s.is_finite() && duration_s > 0.0 {
            self.durations.insert(overlay_id, duration_s);
        }
    }

    pub fn clear_poses(&mut self) {
        self.poses.clear();
    }

    pub fn set_owner_pose(&mut self, owner: StagedOverlayOwner, subtile: [f32; 2], dir64: u8) {
        self.poses.insert(OwnerKey::from(owner), (subtile, dir64 & 63));
    }

    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    pub fn clear_active(&mut self) {
        self.active.clear();
    }

    fn oneshot_duration(&self, overlay_id: u32) -> f32 {
        self.durations
            .get(&overlay_id)
            .copied()
            .unwrap_or(self.default_oneshot_duration_s)
    }

    fn is_expired(&self, entry: &ActiveOverlay, now: Instant) -> bool {
        if entry.looping {
            return false;
        }
        let elapsed = now.saturating_duration_since(entry.started_at).as_secs_f32();
        elapsed >= self.oneshot_duration(entry.overlay_id)
    }

    fn prune_expired(&mut self, now: Instant) {
        let default_dur = self.default_oneshot_duration_s;
        let durations = &self.durations;
        self.active.retain(|_, entry| {
            if entry.looping {
                return true;
            }
            let limit = durations.get(&entry.overlay_id).copied().unwrap_or(default_dur);
            now.saturating_duration_since(entry.started_at).as_secs_f32() < limit
        });
    }

    pub fn collect_inputs(&mut self, now: Instant) -> Vec<LegacyOverlayInput> {
        self.clock = now;
        self.prune_expired(now);
        self.active
            .values()
            .map(|entry| LegacyOverlayInput {
                overlay_id: entry.overlay_id,
                world_x: entry.world_x,
                world_y: entry.world_y,
                elapsed_secs: now.saturating_duration_since(entry.started_at).as_secs_f32(),
                looping: entry.looping,
                dir64: entry.dir64,
            })
            .collect()
    }
}

fn dir64_to_yaw(dir64: u8) -> f32 {
    f32::from(dir64 & 63) * (TAU / 64.0)
}

fn forward_to_dir64(forward: [f32; 3]) -> u8 {
    let yaw = forward[0].atan2(forward[2]).rem_euclid(TAU);
    ((yaw / TAU * 64.0).round() as u32 % 64) as u8
}

impl StagedOverlays for LegacyOverlayTracker {
    fn overlay_pose(&self, owner: StagedOverlayOwner) -> Option<OverlayPose> {
        let &(subtile, dir64) = self.poses.get(&OwnerKey::from(owner))?;
        OverlayPose::new([subtile[0], 0.0, subtile[1]], dir64_to_yaw(dir64), false)
    }

    fn overlay_ready(&self, _row: u16) -> bool {
        true
    }

    fn overlay_playing(&self, serial: u64) -> bool {
        self.active
            .get(&serial)
            .is_some_and(|entry| !self.is_expired(entry, self.clock))
    }

    fn start_overlay(&mut self, row: u16, pose: OverlayPose) -> Option<u64> {
        self.start_aura_overlay(row, pose, None)
    }

    fn start_aura_overlay(
        &mut self,
        row: u16,
        pose: OverlayPose,
        aura: Option<(StagedOverlayOwner, u16)>,
    ) -> Option<u64> {
        if !pose.at[0].is_finite() || !pose.at[2].is_finite() {
            return None;
        }
        let looping = aura.is_some() || table_rows::is_held(row);
        let serial = self.next_serial;
        self.next_serial = self.next_serial.saturating_add(1);
        self.active.insert(
            serial,
            ActiveOverlay {
                overlay_id: u32::from(table_rows::table_id(row)),
                world_x: pose.at[0],
                world_y: pose.at[2],
                dir64: forward_to_dir64(pose.forward),
                started_at: self.clock,
                looping,
            },
        );
        Some(serial)
    }

    fn follow_overlay(&mut self, serial: u64, pose: OverlayPose) {
        if let Some(entry) = self.active.get_mut(&serial) {
            if pose.at[0].is_finite() && pose.at[2].is_finite() {
                entry.world_x = pose.at[0];
                entry.world_y = pose.at[2];
                entry.dir64 = forward_to_dir64(pose.forward);
            }
        }
    }

    fn cut_overlay(&mut self, serial: u64) {
        self.active.remove(&serial);
    }
}
