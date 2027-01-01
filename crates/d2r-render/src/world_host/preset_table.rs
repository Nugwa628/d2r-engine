#![cfg(feature = "map-viewer")]
//! Frame-to-frame cache for resident preset decals, repacking only when pieces or camera change.
use super::preset_decals::{self as pdx, Corners, MaterialKey, PresetFrame};
use d2r_map::generation::piece_decals::PieceDecal;
use d2r_particles::decal_ecs::DecalDefinition;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

pub type DecalList = Arc<Vec<PieceDecal>>;

pub struct Def {
    source: Arc<serde_json::Value>,
    pub def: DecalDefinition,
    pub key: MaterialKey,
    pub ids: Option<[u32; 8]>,
}

pub struct Row {
    pub corners: Corners,
    pub def: u32,
}

struct Kept {
    camera: [u32; 32],
    room: usize,
    records: Vec<[u8; 112]>,
    counts: PresetFrame,
}

#[derive(Default)]
pub struct PresetTable {
    lists: Vec<Weak<Vec<PieceDecal>>>,
    pub rows: Vec<Row>,
    pub defs: Vec<Def>,
    kept: [Option<Kept>; 2],
    oldest: usize,
}

fn camera_key(view: &[f32; 16], projection: &[f32; 16]) -> [u32; 32] {
    std::array::from_fn(|i| if i < 16 { view[i] } else { projection[i - 16] }.to_bits())
}

impl PresetTable {
    /// Follow the loaded pieces' non-empty decal lists; returns whether they changed.
    pub fn follow(&mut self, lists: &[&DecalList]) -> bool {
        if self.lists.len() == lists.len() && self.lists.iter().zip(lists).all(|(a, b)| std::ptr::eq(a.as_ptr(), Arc::as_ptr(b))) {
            return false;
        }
        self.kept = [None, None];
        let mut old: HashMap<usize, Def> = self.defs.drain(..).map(|d| (Arc::as_ptr(&d.source) as usize, d)).collect();
        let mut index: HashMap<usize, u32> = HashMap::new();
        self.rows = Vec::with_capacity(lists.iter().map(|l| l.len()).sum());
        for d in lists.iter().flat_map(|l| l.iter()) {
            let at = Arc::as_ptr(&d.definition) as usize;
            let def = *index.entry(at).or_insert_with(|| {
                self.defs.push(match old.remove(&at) {
                    Some(known) => Def { ids: None, ..known },
                    None => {
                        let def = DecalDefinition::from_json(&d.definition);
                        Def { source: d.definition.clone(), key: pdx::material_key(&def), def, ids: None }
                    }
                });
                self.defs.len() as u32 - 1
            });
            self.rows.push(Row { corners: pdx::corners(&pdx::world_f32(&d.world)), def });
        }
        self.lists = lists.iter().map(|l| Arc::downgrade(l)).collect();
        true
    }

    pub fn reuse(&mut self, view: &[f32; 16], projection: &[f32; 16], room: usize, records: &mut Vec<[u8; 112]>) -> Option<PresetFrame> {
        let camera = camera_key(view, projection);
        let i = self.kept.iter().position(|k| k.as_ref().is_some_and(|k| k.room == room && k.camera == camera))?;
        self.oldest = 1 - i;
        let kept = self.kept[i].as_ref()?;
        records.extend_from_slice(&kept.records);
        Some(PresetFrame { reused: true, ..kept.counts.counts() })
    }

    pub fn keep(&mut self, view: &[f32; 16], projection: &[f32; 16], room: usize, records: &[[u8; 112]], frame: &PresetFrame) {
        let mut store = self.kept[self.oldest].take().map(|k| k.records).unwrap_or_default();
        store.clear();
        store.extend_from_slice(records);
        self.kept[self.oldest] = Some(Kept { camera: camera_key(view, projection), room, records: store, counts: frame.counts() });
        self.oldest = 1 - self.oldest;
    }
}
