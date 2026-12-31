//! Resolve the material for each physical cell from the very same immutable
//! window and logical tile used for the texture copy. The associations last
//! only while the matching window resources remain registered.
use super::{FrameRing, FrameWindow, RING, SelectorCopy};
use crate::map_clutter_draw::{ClutterDomain, CombinedClutter};
use d2r_map::grass::biomes::{self, FrameSlots};
use std::collections::HashMap;
use std::sync::Arc;

const CELLS: usize = (RING * RING) as usize;

/// Only join the verified outdoor materials. Snow and other domains keep
/// their own density overrides and the original single-host path.
pub(super) fn crossing_material(stem: &str) -> bool {
    matches!(
        stem,
        "expansion_town" | "expansion_siege" | "expansion_ruins"
    )
}

#[cfg(test)]
#[test]
fn crossing_material_keeps_snow_and_unrelated_terrain_single_host() {
    for s in ["expansion_town", "expansion_siege", "expansion_ruins"] {
        assert!(crossing_material(s));
    }
    for s in ["expansion_ruins_snow", "act1_outdoors", "act1_town", ""] {
        assert!(!crossing_material(s));
    }
}

#[derive(Default)]
pub(super) struct Materials {
    pub origin: Option<[i32; 2]>,
    pub cached: Option<Box<Cached>>,
    pub slots: FrameSlots,
    pub combined: Option<CombinedClutter>,
    pub atlases: Vec<(u32, wgpu::Texture)>,
}

pub(super) struct Cached {
    pub selectors: [u8; CELLS],
    pub rows: [Option<Arc<[u8]>>; 4],
}

use super::super::secondary::{Material, RUINS, SIEGE};

pub(super) struct Binding<'a> {
    pub atlas: &'a wgpu::Texture,
    pub grass_cb11: &'a Arc<[u8]>,
    clutter: &'a Arc<ClutterDomain>,
}

impl<'a> Binding<'a> {
    fn primary(w: &'a FrameWindow) -> Option<Self> {
        Some(Self {
            atlas: &w.atlas,
            grass_cb11: &w.grass_cb11,
            clutter: w.clutter.as_ref()?,
        })
    }
    fn secondary(m: &'a Material) -> Self {
        Self {
            atlas: &m.atlas,
            grass_cb11: &m.grass_cb11,
            clutter: &m.clutter,
        }
    }
}

// A registered primary always wins. The additional route is bounded to
// frames with exactly the two verified outdoor owners, even in a wider act.
fn choose<T>(
    primary: Option<T>,
    candidate: Option<T>,
    slots: &FrameSlots,
    name: &str,
) -> Option<T> {
    primary.or_else(|| {
        if name == RUINS
            && slots.iter().count() == 2
            && slots.slot(SIEGE).is_some()
            && slots.slot(RUINS).is_some()
        {
            candidate
        } else {
            None
        }
    })
}

#[test]
fn secondary_donor_cannot_change_slots_or_displace_a_primary() {
    let mut names = [""; CELLS];
    names[9] = SIEGE;
    names[28] = RUINS;
    let (active, selected) = assign_resident(&FrameSlots::default(), names).unwrap();
    assert_eq!(choose(None, Some(7), &active, RUINS), Some(7));
    assert_eq!(choose(Some(3), Some(7), &active, RUINS), Some(3));
    assert_eq!(choose(None, None::<u8>, &active, RUINS), None);
    assert_eq!(choose(None, Some(7), &active, SIEGE), None);
    assert_eq!(
        assign_resident(&active, names),
        Some((active.clone(), selected))
    );
    names[10] = "expansion_town";
    let (wider, _) = assign_resident(&active, names).unwrap();
    assert_eq!(choose(None, Some(7), &wider, RUINS), None);
    names[9] = "";
    let (town, _) = assign_resident(&active, names).unwrap();
    assert_eq!(choose(None, Some(7), &town, RUINS), None);
    names[10] = "";
    assert!(assign_resident(&active, names).is_none());
}

pub(super) struct Plan<'a> {
    pub slots: FrameSlots,
    pub selectors: [u8; CELLS],
    pub materials: Vec<(u8, Binding<'a>)>,
}

impl<'a> Plan<'a> {
    /// A cell without a resident source is masked during placement. A resident
    /// cell without a verified owner or matching atlas still prevents mixing.
    pub fn resolve(
        origin: [i32; 2],
        windows: &'a HashMap<String, FrameWindow>,
        dst: &wgpu::Texture,
        previous: &FrameSlots,
        siege_host: bool,
    ) -> Option<Self> {
        // Every active stem needs an independent atlas. Avoid a full scan for
        // single-domain terrain, even when many windows are resident.
        let mut stems = windows
            .values()
            .filter(|w| w.clutter.is_some())
            .map(|w| w.biome.as_str());
        let first = stems.next()?;
        if !stems.any(|stem| stem != first) && !windows.values().any(|w| w.secondary.is_some()) {
            return None;
        }
        let mut names = [""; CELLS];
        let mut candidate: Option<&Material> = None;
        let mut ready = siege_host;
        for (i, name) in names.iter_mut().enumerate() {
            let cell = FrameRing::cell(origin, [i as i32 % RING, i as i32 / RING]);
            let Some((_, w)) = windows
                .iter()
                .filter(|(_, w)| w.holds(cell))
                .min_by_key(|(k, _)| *k)
            else {
                continue;
            };
            if !SelectorCopy::compatible(&w.ring[1], dst) {
                return None;
            }
            *name = w
                .tile_biomes
                .stem(&w.biome, [cell[0] - w.cells[0], cell[1] - w.cells[1]])?;
            // Only a window actually supplying Ruins cells is a candidate.
            // Every such contributor must have the same material ready.
            if *name == RUINS && ready {
                if let Some(m) = w.secondary.as_ref() {
                    if let Some(previous) = candidate {
                        ready = std::ptr::eq(m, previous)
                            || (previous.atlas == m.atlas
                                && previous.grass_cb11 == m.grass_cb11
                                && Arc::ptr_eq(&previous.clutter, &m.clutter));
                    } else {
                        candidate = Some(m);
                    }
                } else {
                    ready = false;
                }
            }
            if !crossing_material(name) {
                return None;
            }
        }
        let (slots, selectors) = assign_resident(previous, names)?;
        let mut materials = Vec::new();
        for (slot, name) in slots.iter() {
            let primary = windows
                .iter()
                .filter(|(_, w)| {
                    w.biome == name && w.clutter.is_some() && w.tile_biomes.verified(&w.biome)
                })
                .min_by_key(|(k, _)| *k)
                .and_then(|(_, w)| Binding::primary(w));
            let secondary = candidate.filter(|_| ready).map(Binding::secondary);
            let supplemental = primary.is_none();
            let w = choose(primary, secondary, &slots, name)?;
            if super::trace() && supplemental {
                eprintln!("grass tile material origin={origin:?} owner={name} slot={slot}");
            }
            biomes::single_biome_rows(w.grass_cb11).ok()?;
            materials.push((slot, w));
        }
        Some(Self {
            slots,
            selectors,
            materials,
        })
    }

    pub fn domains(&self) -> Vec<(u8, &Arc<ClutterDomain>)> {
        self.materials
            .iter()
            .map(|(slot, w)| (*slot, w.clutter))
            .collect()
    }

    pub fn same_atlases(&self, state: &Materials) -> bool {
        state.slots == self.slots
            && state
                .atlases
                .iter()
                .map(|(s, a)| (*s, a))
                .eq(self.materials.iter().map(|(s, w)| (u32::from(*s), w.atlas)))
    }
}

fn assign_resident(
    previous: &FrameSlots,
    names: [&str; CELLS],
) -> Option<(FrameSlots, [u8; CELLS])> {
    let mut slots = previous.clone();
    if slots
        .update(names.iter().copied().filter(|s| !s.is_empty()))
        .ok()?
        .count_ones()
        < 2
    {
        return None;
    }
    // The blend table still requires a valid slot for masked cells.
    let first = slots.iter().next()?.0;
    let selectors = names.map(|name| {
        if name.is_empty() {
            first
        } else {
            slots.slot(name).expect("assigned resident")
        }
    });
    Some((slots, selectors))
}

#[test]
fn sparse_materials_keep_resident_assignments_without_reserving_a_slot_for_holes() {
    let mut names = [""; CELLS];
    let initial = FrameSlots::default();
    assert!(assign_resident(&initial, names).is_none());
    names[31] = "expansion_town";
    assert!(assign_resident(&initial, names).is_none());
    names[32] = "expansion_siege";
    names[323] = "expansion_ruins";
    let (active, old) = assign_resident(&initial, names).unwrap();
    names[31] = "";
    let (remaining, new) = assign_resident(&active, names).unwrap();
    assert_eq!(remaining.iter().count(), 2);
    assert_ne!(new[32], new[323]);
    assert_eq!((new[32], new[323]), (old[32], old[323]));
    assert!(new.iter().all(|&n| n == new[32] || n == new[323]));
}
