//! Monster units whose state is supplied from outside the engine and drawn by the existing monster
//! renderer. The supplier is an external authority, for example a game server or a recorded session.
//!
//! - **Drawn by** `map_cows::Cows`, with the same shared per-kind actor sets (skeleton, meshes, clips,
//!   textures, attachments) as every simulated unit. There is no second renderer: the Cows stage takes these
//!   units as a third source, beside `map_units` and the companions.
//! - **Never simulated.** An external unit is not in `UnitRegistry`. No spawn rule, AI, path, damage, HP,
//!   regeneration, corpse or orb code sees it, so the ordinary Evil Survivors simulation is unchanged. The
//!   supplier owns position, class, mode, clip time and life.
//! - **No defaults are invented.** A unit without a facing is not drawn. A unit whose kind the host did not load
//!   is not drawn. A mode without an engine clip mode cannot be stored. No unit exists until a supplier calls
//!   [`ExternalUnits::set`].
//!
//! Ids: an external unit's renderer id is its supplier key with [`EXTERNAL_BIT`] set:
//! - bit 62 set, bit 63 clear;
//! - registry ids count up from 1 and never reach bit 62;
//! - companion ids carry bit 63 (`companions::FRIENDLY_BIT`).
//!
//! Existing pick code behaves as follows with these ids:
//! - The title pick (`monster_title_at`) asks the corpse module for a displayed identity. It has none for these
//!   ids, so the viewer's own picks never return an external unit.
//! - A host reads per-unit drawn bounds with `Cows::external_bounds` instead.
//!
//! What the render host must supply is listed on [`ExternalUnit`].

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use d2r_assets::monster_catalog::parts::PartSelection;

use crate::map_units::{UnitId, UnitMode};

/// Renderer-id bit of an external unit.
pub const EXTERNAL_BIT: u64 = 1 << 62;
/// Largest supplier key.
pub const EXTERNAL_KEY_MAX: u64 = EXTERNAL_BIT - 1;
const FRIENDLY_BIT: u64 = 1 << 63;

/// Renderer id of supplier key `key`; `None` when the key does not fit below bit 62.
pub fn external_id(key: u64) -> Option<UnitId> {
    (key <= EXTERNAL_KEY_MAX).then_some(key | EXTERNAL_BIT)
}

/// Supplier key of a renderer id; `None` for registry and companion ids.
pub fn external_key(id: UnitId) -> Option<u64> {
    (id & FRIENDLY_BIT == 0 && id & EXTERNAL_BIT != 0).then_some(id & EXTERNAL_KEY_MAX)
}

/// Every engine mode, for the token lookup.
const MODES: [UnitMode; 15] = [
    UnitMode::Neutral,
    UnitMode::Walk,
    UnitMode::Run,
    UnitMode::Attack1,
    UnitMode::Attack2,
    UnitMode::Cast,
    UnitMode::GetHit,
    UnitMode::Block,
    UnitMode::Knockback,
    UnitMode::Skill1,
    UnitMode::Skill2,
    UnitMode::Skill3,
    UnitMode::HirelingJab,
    UnitMode::Death,
    UnitMode::Dead,
];

/// The engine mode of a classic two-letter token (`UnitMode::token`). `None` for a token without an engine
/// mode (S4): such a unit cannot be stored.
pub fn mode_from_token(token: &str) -> Option<UnitMode> {
    MODES.into_iter().find(|m| m.token() == token)
}

/// Classic monmode rows (public monmode.txt: DT=0 … RN=15).
const MONMODE_TOKENS: [&str; 16] = ["DT", "NU", "WL", "GH", "A1", "A2", "BL", "SC", "S1", "S2", "S3", "S4", "DD", "KB", "SQ", "RN"];

/// The engine mode of a monmode row, as the classic protocol and tables number modes.
pub fn mode_from_monmode(row: u8) -> Option<UnitMode> {
    mode_from_token(MONMODE_TOKENS.get(usize::from(row))?)
}

/// The running mode change of an external unit, for the crossfade the `Cows` stage draws: the
/// outgoing mode, its clip clock now (raw seconds since that mode began; the stage wraps a looped clip and holds
/// a one-shot at its end) and the seconds since the change. The fade length comes from the kind's installed state
/// machine (`map_cows`, move notes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitFade {
    pub from: UnitMode,
    pub from_t: f32,
    pub elapsed: f32,
    /// The outgoing skill-bound clip (`sq_state::Drawn::clip`); None: `from`'s own clip.
    pub from_clip: Option<&'static str>,
}

/// One externally supplied unit: everything the renderer reads, and nothing it would have to guess.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalUnit {
    /// monstats `Id`. Drawn only when the host loaded this kind into its `Cows` (`load_kinds`).
    pub monstats: String,
    /// HD world position. y is the ground height there, which the host takes from its terrain.
    pub pos: [f32; 3],
    /// Ground direction, radians `atan2(dz, dx)`, as `Unit::facing`. `None` (no source) means not drawn.
    pub facing: Option<f32>,
    pub mode: UnitMode,
    /// Seconds into the mode's clip at the 1x source clock: host time since the mode began. The stage loops
    /// looped modes, clamps one-shots and holds Dead at 0, as for every unit.
    pub clip_t: f32,
    /// Life fraction 0..=1, for the host's presentation (title bar). The renderer does not read it.
    pub life: f32,
    /// Right-hand and shield attachment codes (`UnitKind::components` entries). `None` draws no attachment.
    /// Used when [`Self::parts`] is `None`; with parts the codes come from the selection.
    pub rh: Option<String>,
    pub sh: Option<String>,
    /// Visibility mode requested by a confirmed Ghostly monster assignment.
    pub ghostly_mode: Option<u8>,
    /// The server's model part choice (`0xAC` components through the class lists; the client's
    /// `ModelParts::shared`). `Some`: the unit draws its selected body (a mask over the kind's shared selectable set)
    /// and RH / SH items (`map_cows::appearance`); `None` (components not sent or not read): the kind's
    /// default body and `rh` / `sh`.
    pub parts: Option<Arc<PartSelection>>,
    /// Server-confirmed body colour shift (states.txt `colorshift`, 1-based: 108 freeze/cold,
    /// 104 poison, 73 revive `ColorTransform_072`), drawn by `ColdBodies::stage_cow`.
    pub color_shift: Option<u32>,
}

/// Bit flags forwarded from server-confirmed monster `unit_states`
/// (`STATE_FREEZE = 1`, `STATE_COLD = 11`, `STATE_POISON = 2`). `D2R_MONSTER_STATES=0` disables.
pub const EXT_STATE_FROZEN: u8 = 1 << 0;
pub const EXT_STATE_COLD: u8 = 1 << 1;
pub const EXT_STATE_POISON: u8 = 1 << 2;
/// `STATE_INVIS` (states.txt row 146 `invis`), forwarded in the same flags by the client
/// (`wire::fold_state_flags`) when `D2R_UNIT_INVIS` is on (default). The slice-1 unit caster treats it as opacity 0 (no shadow). PUBLIC classic
/// reconstruction: `DrawUnitShadows` (Gfx.cpp) rejects a unit with the state, Wall2.cpp culls the unit;
/// D2R parity HYPOTHESIS. The body draw leaves the unit out too ([`invis_body_on`]).
pub const EXT_STATE_INVIS: u8 = 1 << 3;
/// The `invis` state id (states.txt; the client's `wire::STATE_INVIS`).
pub const STATE_INVIS: u8 = 146;

/// Whether a unit with [`EXT_STATE_INVIS`] is left out of the world draw
/// (`D2R_UNIT_INVIS_BODY`, default on). PUBLIC classic reconstruction (redivivus `Wall2.cpp` `DRAW_WORLD_Unit`):
/// a monster or object with `STATE_invis` is not drawn at all, with no owner or ally exception; players are not
/// culled there. D2R parity remains a HYPOTHESIS pending an HD check.
pub fn invis_body_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UNIT_INVIS_BODY").map_or(true, |v| v.trim() != "0"))
}

/// Whether a unit with the forwarded state `flags` is left out of the world draw (switch `on`). Only the
/// invis bit hides; freeze, cold and poison only tint (`map_cold::colour_look`).
pub fn hidden_by_invis(flags: u8, on: bool) -> bool {
    on && flags & EXT_STATE_INVIS != 0
}

/// Whether the external unit `key` (`world_frame::server_key`) is hidden by the invis state
/// ([`hidden_by_invis`] with `D2R_UNIT_INVIS_BODY`). The 0x11 state overlays of a hidden monster get no
/// pose, so they are cut and the held ones restart when it shows again. PUBLIC classic: `DRAW_WORLD_Unit` skips the
/// whole unit, overlays included. D2R: the HD attached-prefab builder sets visibility 0 for an owner with the
/// no-draw flag (SOURCE STATIC, re_c); the per-frame rerun stays UNRESOLVED.
pub fn hidden_key(key: u64) -> bool {
    invis_body_on() && monster_states_on() && hidden_by_invis(with_external_units(|u| u.state_flags(key)), true)
}

#[cfg(test)]
mod invis_body_tests {
    use super::*;

    #[test]
    fn invis_hides_only_with_the_bit() {
        for flags in 0u8..16 {
            assert_eq!(hidden_by_invis(flags, true), flags & 8 != 0, "flags {flags:#b}");
            assert!(!hidden_by_invis(flags, false), "switch off draws every unit (flags {flags:#b})");
        }
        // The tint bits never hide a unit.
        assert!(!hidden_by_invis(EXT_STATE_FROZEN | EXT_STATE_COLD | EXT_STATE_POISON, true));
        assert!(hidden_by_invis(EXT_STATE_INVIS | EXT_STATE_COLD, true));
    }

    #[test]
    fn overlay_hide_follows_the_store() {
        let key = (0x3a9u64 << 32) | 0x51209;
        with_external_units(|u| u.set_state_flags(key, EXT_STATE_INVIS | EXT_STATE_POISON));
        assert!(hidden_key(key));
        with_external_units(|u| u.set_state_flags(key, EXT_STATE_POISON));
        assert!(!hidden_key(key));
        with_external_units(|u| u.set_state_flags(key, 0));
        assert!(!hidden_key(key));
    }
}

pub fn monster_states_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MONSTER_STATES").map_or(true, |v| v.trim() != "0"))
}

/// The external units of one engine instance.
#[derive(Clone, Debug, Default)]
pub struct ExternalUnits {
    units: BTreeMap<u64, ExternalUnit>,
    revision: u64,
    /// The running mode fades by supplier key ([`UnitFade`]).
    fades: BTreeMap<u64, UnitFade>,
    /// Server-confirmed monster state flags by supplier key.
    state_flags: BTreeMap<u64, u8>,
    /// The skill-bound clip a unit draws in its mode by supplier key (`sq_state`).
    clips: BTreeMap<u64, &'static str>,
    /// Position and facing of the fed units that are not drawn (loading or missing body), by supplier key.
    undrawn: BTreeMap<u64, ([f32; 3], Option<f32>)>,
}

impl ExternalUnits {
    /// Creates or replaces the unit under `key`. `false` (nothing stored) for a key above
    /// [`EXTERNAL_KEY_MAX`].
    pub fn set(&mut self, key: u64, unit: ExternalUnit) -> bool {
        if key > EXTERNAL_KEY_MAX {
            return false;
        }
        self.units.insert(key, unit);
        self.revision += 1;
        true
    }
    /// Removes the unit. Its per-unit renderer state goes at the next stage, which no longer sees it.
    pub fn remove(&mut self, key: u64) -> bool {
        self.fades.remove(&key);
        self.state_flags.remove(&key);
        self.clips.remove(&key);
        let removed = self.units.remove(&key).is_some();
        self.revision += u64::from(removed);
        removed
    }
    /// Removes every unit (a new world, or the supplier left).
    pub fn clear(&mut self) {
        self.fades.clear();
        self.state_flags.clear();
        self.clips.clear();
        self.undrawn.clear();
        if !self.units.is_empty() {
            self.units.clear();
            self.revision += 1;
        }
    }
    pub fn get(&self, key: u64) -> Option<&ExternalUnit> {
        self.units.get(&key)
    }
    /// Replaces the poses of the fed units that are not drawn.
    pub fn set_undrawn(&mut self, undrawn: BTreeMap<u64, ([f32; 3], Option<f32>)>) {
        self.undrawn = undrawn;
    }
    /// Position and facing of every fed unit, drawn or not.
    pub fn poses(&self) -> impl Iterator<Item = (u64, ([f32; 3], Option<f32>))> {
        self.units.iter().map(|(k, u)| (*k, (u.pos, u.facing))).chain(self.undrawn.iter().map(|(k, pose)| (*k, *pose)))
    }
    /// Record server-confirmed state flags for an external unit.
    pub fn set_state_flags(&mut self, key: u64, flags: u8) {
        if flags == 0 {
            self.state_flags.remove(&key);
        } else {
            self.state_flags.insert(key, flags);
        }
    }
    /// Query state flags for an external unit by supplier key.
    pub fn state_flags(&self, key: u64) -> u8 {
        self.state_flags.get(&key).copied().unwrap_or(0)
    }
    /// Sets (or with `None` ends) the unit's running mode fade.
    pub fn set_fade(&mut self, key: u64, fade: Option<UnitFade>) {
        match fade {
            Some(f) => {
                self.fades.insert(key, f);
            }
            None => {
                self.fades.remove(&key);
            }
        }
    }
    /// The running fades by renderer id.
    pub fn fades(&self) -> std::collections::HashMap<UnitId, UnitFade> {
        self.fades.iter().filter(|(k, _)| self.units.contains_key(k)).map(|(k, f)| (*k | EXTERNAL_BIT, *f)).collect()
    }
    /// Sets (or with `None` ends) the skill-bound clip the unit draws in its mode (`sq_state`).
    pub fn set_clip(&mut self, key: u64, clip: Option<&'static str>) {
        match clip {
            Some(c) => {
                self.clips.insert(key, c);
            }
            None => {
                self.clips.remove(&key);
            }
        }
    }
    /// The skill-bound clips by renderer id.
    pub fn clips(&self) -> std::collections::HashMap<UnitId, &'static str> {
        self.clips.iter().filter(|(k, _)| self.units.contains_key(k)).map(|(k, c)| (*k | EXTERNAL_BIT, *c)).collect()
    }
    /// Units in key order.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &ExternalUnit)> {
        self.units.iter().map(|(k, u)| (*k, u))
    }
    pub fn len(&self) -> usize {
        self.units.len()
    }
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }
    /// Grows on every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The renderer's view: every unit with a facing, as `map(unit, renderer id, facing)`, in key order.
    pub fn render_units<T>(&self, mut map: impl FnMut(&ExternalUnit, UnitId, f32) -> T) -> Vec<T> {
        self.units.iter().filter_map(|(k, u)| Some(map(u, *k | EXTERNAL_BIT, u.facing?))).collect()
    }
}

static EXTERNAL: Mutex<ExternalUnits> = Mutex::new(ExternalUnits {
    units: BTreeMap::new(),
    revision: 0,
    fades: BTreeMap::new(),
    state_flags: BTreeMap::new(),
    clips: BTreeMap::new(),
    undrawn: BTreeMap::new(),
});

/// Read server-confirmed state flags for a renderer id.
pub fn state_flags_by_id(id: UnitId) -> u8 {
    let Some(key) = external_key(id) else {
        return 0;
    };
    if !monster_states_on() {
        return 0;
    }
    with_external_units(|u| u.state_flags(key))
}

/// The process's external units (the store the `Cows` stage reads).
pub fn with_external_units<R>(f: impl FnOnce(&mut ExternalUnits) -> R) -> R {
    f(&mut EXTERNAL.lock().unwrap_or_else(|e| e.into_inner()))
}

/// [`ExternalUnits::render_units`] of the process store (the Cows stage hook).
pub fn render_units<T>(map: impl FnMut(&ExternalUnit, UnitId, f32) -> T) -> Vec<T> {
    with_external_units(|u| u.render_units(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(facing: Option<f32>) -> ExternalUnit {
        ExternalUnit { monstats: "fallen1".into(), pos: [10_000., 0., 10_200.], facing, mode: UnitMode::Walk, clip_t: 0.25, life: 0.5, rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None }
    }

    #[test]
    fn ids_stay_apart_from_registry_and_companions() {
        let id = external_id(0x0000_0001_1122_3344).unwrap();
        assert_eq!(external_key(id), Some(0x0000_0001_1122_3344));
        assert!(id < 1 << 63, "the title pick's hostile range, where the corpse module has no identity for it");
        assert_eq!(external_key(7), None, "registry id");
        assert_eq!(external_key(7 | FRIENDLY_BIT), None, "companion id");
        assert_eq!(external_key(7 | FRIENDLY_BIT | EXTERNAL_BIT), None);
        assert_eq!(external_id(EXTERNAL_BIT), None);
    }

    #[test]
    fn modes_follow_the_classic_tokens() {
        for m in MODES {
            assert_eq!(mode_from_token(m.token()), Some(m));
        }
        assert_eq!(mode_from_monmode(0), Some(UnitMode::Death));
        assert_eq!(mode_from_monmode(1), Some(UnitMode::Neutral));
        assert_eq!(mode_from_monmode(4), Some(UnitMode::Attack1));
        assert_eq!(mode_from_monmode(12), Some(UnitMode::Dead));
        assert_eq!(mode_from_monmode(13), Some(UnitMode::Knockback));
        assert_eq!(mode_from_monmode(14), Some(UnitMode::HirelingJab));
        assert_eq!(mode_from_monmode(15), Some(UnitMode::Run));
        assert_eq!((mode_from_monmode(11), mode_from_monmode(16)), (None, None));
    }

    #[test]
    fn store_draws_only_units_with_a_facing() {
        let mut s = ExternalUnits::default();
        assert!(s.set(1, unit(Some(0.5))) && s.set(2, unit(None)));
        assert!(!s.set(EXTERNAL_BIT, unit(Some(0.))));
        let drawn = s.render_units(|u, id, f| (id, f, u.mode));
        assert_eq!(drawn, [(1 | EXTERNAL_BIT, 0.5, UnitMode::Walk)]);
        let r = s.revision();
        assert!(s.remove(1) && !s.remove(1));
        assert_eq!(s.revision(), r + 1);
        s.clear();
        assert!(s.is_empty() && s.render_units(|_, id, _| id).is_empty());
    }

    #[test]
    fn sq_clip_channel_follows_the_unit() {
        let mut s = ExternalUnits::default();
        assert!(s.set(3, unit(Some(0.))));
        s.set_clip(3, Some("attack2"));
        s.set_clip(4, Some("cast")); // no unit 4: not offered
        assert_eq!(s.clips().into_iter().collect::<Vec<_>>(), [(3 | EXTERNAL_BIT, "attack2")]);
        s.set_clip(3, None);
        assert!(s.clips().is_empty());
        s.set_clip(3, Some("attack2"));
        assert!(s.remove(3));
        assert!(s.set(3, unit(Some(0.))));
        assert!(s.clips().is_empty(), "a removed unit leaves no clip behind");
    }
}
