//! d2r-render-skills: particles, skills, units, casts and the world frame below the world host.
//! Re-exports `d2r_render_scene`, so every lower module is reachable here and in `d2r_render`.
// pretrans: the GPL translator crates are never linked; their API names resolve to the GPL-free
// client, which runs each translation in dxbc-shader-translator.exe.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
pub use d2r_render_scene::*;
/// Retail-row identity of skill ids (`retail(id)`, `SkillIdentity`) for the ID-keyed presenters.
pub use d2r_assets::skill_identity;

#[cfg(test)]
mod actor_tests;
// The world-frame actor set of server objects and its host trait live in `object_pick/actors.rs`, mounted
// here (same `map-shadow` gate as `world_frame::actors`, which it implements). No monster file mounts it.
#[cfg(feature = "map-shadow")]
pub mod runcast;
#[cfg(feature = "map-shadow")]
pub mod object_pick {
    pub use d2r_render_scene::object_pick::*;
    pub mod actors;
}
#[doc(hidden)]
pub mod host_jobs;
// monster: unit registry of the playable viewer (pure CPU).
pub mod map_units;
pub mod corpse;
pub mod ground_item;
// Server ground items as a world-frame actor set (original HD dropped-item models,
// the installed Ground drop clip, drawn-only boxes by supplier key).
#[cfg(feature = "map-viewer")]
pub mod ground_actors;
// The ground asset of a gold pile by its amount (four HD pile sizes).
pub mod gold_ground;
// monster: monster spawning and chase AI (pure CPU).
pub mod map_monsters;
// Externally supplied monster units (a server, a recording) drawn by map_cows; never simulated.
pub mod map_external_units;
// SQ / SC clip selection by the server's used skill (Option A); drawn by map_cows.
pub mod sq_state;
// The camera shake of a monster skill (skills.txt cltdofunc 75, Siege Beast Stomp) on its action frame.
pub mod cast_shake;
/// path: each monster kind thinks with its own classic AI function from its monstats row.
pub mod map_monster_ai;
/// path: monster-owned missiles (missiles.txt row from the monster at its shoot frame).
pub mod map_monster_missile;
pub mod map_player_hit;
/// Bone worlds of drawn monster units for their clip effects (pure CPU store).
pub mod map_monfx_bones;
// monster: the registry monsters drawn as installed skinned actors (shared set, per-cow skin).
#[cfg(feature = "map-shadow")]
pub mod map_cows;
// Monster knockback (KB mode, slide on the collision grid; pure CPU).
pub mod map_knockback;
// The cold state colour shift on chilled monsters (pure part always; GPU with map-shadow).
pub mod map_cold;
/// Per-frame monster CPU skin + pose on the workers pool, any monster kind.
#[cfg(feature = "map-shadow")]
pub mod preskin;
/// bundles D1: frame event timeline with the hal split of every finish (D2R_TIMELINE=<csv>; timing only).
#[cfg(feature = "gpu")]
pub mod timeline;
// hitch: monster fur prepared off the frame thread (programs + shared hair bind per kind).
#[cfg(feature = "map-shadow")]
pub mod fur_ready;
#[cfg(feature = "map-shadow")]
pub mod map_avatar;
// weaponcast: the Sorceress weapon class (clips per held weapon) and the held item draw.
#[cfg(feature = "map-shadow")]
pub mod weaponcast;
// Slice-0 casters of the other players' held items (item shadowMask, as the hero's).
#[cfg(feature = "map-shadow")]
pub mod held_casters;
// Any hero class of the install as the skill-test avatar (actor + skills from the tables).
#[cfg(feature = "map-shadow")]
pub mod classes;
#[cfg(feature = "map-shadow")]
pub mod frontend_hero; // Character create / select heroes from installed data
#[cfg(feature = "map-shadow")]
pub mod equip; // equip: worn equipment on the connected heroes
#[cfg(feature = "map-shadow")]
pub mod attack; // The connected local player's Attack clip and mode clock
#[cfg(feature = "map-shadow")]
pub mod frameworker; // The frame's scoped workers on persistent threads (no thread start or exit in a frame)
// The cast effects of the non-Sorceress class skills (skill-test mode only).
#[cfg(feature = "map-particles")]
pub mod classfx;
// andariel (runcast night order 2): Andariel unit side, pure CPU (the clip-loading test needs map-shadow).
pub mod andariel;
pub mod duriel; // Duriel unit side
#[cfg(feature = "map-particles")]
pub mod map_particles;
// hitch: equipment effect programs loaded off the frame thread (torch flame).
#[cfg(feature = "map-particles")]
pub mod effect_preload;
// light1124: particle Light layers of live programs -> map point lights (camp fires, skill casts).
#[cfg(feature = "map-particles")]
#[path = "map_particles/lights.rs"]
pub mod map_particle_lights;
// First-start preparation list (orb bundles; CPU converters).
pub mod prepared;
/// pretrans: manifest of the start preparations written by the translator build.
#[cfg(test)]
mod pretrans_tests;
// world (monster): the domain-neutral world frame contract (hosts: the d2r-es viewer, the parity client);
// CPU types always, the host trait with gpu, the actor-set sites with map-shadow.
pub mod world_frame;
// Footstep surface VFX of the hero and the engine terrain layer map.
#[cfg(feature = "map-viewer")]
pub mod footprint;
// Shape-shifted players drawn as their disguise monster (monster path).
#[cfg(feature = "map-shadow")]
pub mod shapeshift;
// The item-granted state overlays (full-set glow, Trang-Oul cast) of the players.
#[cfg(feature = "map-viewer")]
pub mod itemstate;
// world step 1 (monster): the world renderer's device recipe, moved from the d2r-es viewer's scene.rs.
#[cfg(feature = "gpu")]
pub mod world_device;
/// crates/world-host: the part of the world host the lower layers read. The world host itself
/// (`d2r_render::world_host`) re-exports it; files stay under src/world_host/.
pub mod world_host {
    pub use d2r_render_scene::world_host::*;
    /// generated (step 4): the plan engines of the open world and the window biome rule (read below the world host).
    #[cfg(feature = "map-viewer")]
    pub mod plan_engines;
    /// scene_hooks (step 5c): the host hook table of the Scene core's product calls.
    #[cfg(feature = "map-viewer")]
    pub mod scene_hooks;
    /// Class-independent item effects (torch flame) for every host; a hostless scene (client) opts in.
    #[cfg(feature = "map-viewer")]
    pub mod item_fx;
    #[cfg(feature = "map-viewer")]
    pub mod scene_workers;
    #[cfg(feature = "map-viewer")]
    pub mod population;
    #[cfg(feature = "map-viewer")]
    pub mod others; // Other player units of the connected world
    /// The object FX world state, definition parser and live-retry rule (read below
    /// the world host).
    #[cfg(feature = "map-viewer")]
    pub mod object_state;
}

// Tests of lower modules that also use the particle engine or the scene.
#[cfg(all(test, feature = "map-display"))]
mod lift_refl_tests;
#[cfg(all(test, feature = "iridia-adapter"))]
mod precise_stage_gpu_tests;
#[cfg(all(test, feature = "map-particles"))]
mod resolve_gpu_tests;
