//! World-owned item identity. A rejected summon leaves the exact roll on the ground.
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Mutex;

// The server ground-item set reuses the HD dropped-item appearance.
#[cfg(feature = "map-viewer")]
pub mod appearance;
#[cfg(feature = "map-viewer")]
mod loot;
#[cfg(feature = "map-shadow")]
pub use d2r_render_scene::ground_item::*;
#[cfg(feature = "map-viewer")]
pub mod scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemHandle(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Weapon,
    Armor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroundItemBase {
    pub kind: ItemKind,
    pub two_handed: bool,
    pub body_locations: [String; 2],
    pub weapon_class: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroundItem {
    pub code: String,
    pub item_type: String,
    pub level: u32,
    pub pos: [f32; 3],
    pub base: GroundItemBase,
    pub stats: BTreeMap<String, i32>,
    pub identified: bool,
    pub bitfield1: u32,
}

impl GroundItem {
    pub fn eligible(&self) -> bool {
        self.identified && self.bitfield1 & 2 != 0
    }
}

#[derive(Default)]
struct Registry {
    next: u64,
    items: BTreeMap<ItemHandle, GroundItem>,
}
static WORLD: Mutex<Registry> = Mutex::new(Registry {
    next: 0,
    items: BTreeMap::new(),
});

impl Registry {
    fn insert(&mut self, item: GroundItem) -> ItemHandle {
        self.next = self
            .next
            .checked_add(1)
            .expect("world item identity exhausted");
        let id = ItemHandle(self.next);
        self.items.insert(id, item);
        id
    }
    fn consume(&mut self, id: ItemHandle, admit: impl FnOnce(&GroundItem) -> bool) -> bool {
        if !self
            .items
            .get(&id)
            .is_some_and(|item| item.eligible() && admit(item))
        {
            return false;
        }
        self.items.remove(&id);
        true
    }
}

pub fn resolve(id: ItemHandle) -> Option<GroundItem> {
    WORLD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .items
        .get(&id)
        .cloned()
}

pub fn aim(skill: u32, id: ItemHandle) -> Option<[f32; 3]> {
    if !crate::skill_identity::retail(skill) || skill != 90 {
        return None;
    }
    let world = WORLD.lock().unwrap_or_else(|e| e.into_inner());
    world
        .items
        .get(&id)
        .filter(|item| item.eligible())
        .map(|item| item.pos)
}

/// The admission callback has exclusive access to this roll and must not re-enter the item registry.
pub fn consume_if(id: ItemHandle, admit: impl FnOnce(&GroundItem) -> bool) -> bool {
    WORLD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .consume(id, admit)
}

thread_local! { static PRESS: Cell<Option<ItemHandle>> = const { Cell::new(None) }; }
pub fn pressed(skill: u32) -> Option<ItemHandle> {
    (crate::skill_identity::retail(skill) && skill == 90).then(|| PRESS.get()).flatten()
}

pub fn with_press<T>(id: Option<ItemHandle>, cast: impl FnOnce() -> T) -> T {
    struct Restore(Option<ItemHandle>);
    impl Drop for Restore {
        fn drop(&mut self) {
            PRESS.set(self.0);
        }
    }
    let _guard = Restore(PRESS.replace(id));
    cast()
}
