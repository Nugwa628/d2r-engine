//! world step 3 (monster): world-frame host modules in the engine, moved unchanged from the d2r-es viewer
//! (`map-viewer/<module>.rs`; the only edit is `d2r_render::` -> `crate::`). Every host of the world frame (the
//! viewer, the parity client) uses the same submit order, prewarm order, refusals, caster wait, visual events,
//! particle prewarm hand-over and start gate.
//! Step 4 adds the world clock (`world_time`) and the map sources (`rof`, `generated`); the only edits are
//! `d2r_render::` -> `crate::`, `pub(super)` / `pub(crate)` -> `pub` and one literal key in an ignored test.
//! No product knowledge (play, monsters, UI, ES); the map sources use d2r-map / d2r-game, engine crates already.

// crates/world-host: the submodules the lower layers read (extent, scene hooks, item FX, population and
// scene workers, other players, plan engines, object FX state) live in d2r-render-core's world_host.
pub use d2r_render_skills::world_host::*;

/// submit: early in-order segment submits (binder 900 segments).
#[cfg(all(feature = "map-traversal", feature = "map-shadow"))]
pub mod submit;
pub mod frame_end;
/// order: AlphaThreshold programs first in the prewarm order.
pub mod order;
/// refusals: per-item refusals and their receipt.
pub mod refusals;
/// caster_wait: capped wait of Standard / foliage binds for the caster warm worker.
pub mod caster_wait;
/// The Standard props timeline of an opened world's first frames (log only).
pub mod reveal_parts;
/// The Standard source checks on a pool of facts threads.
pub mod standard_facts;
/// vis_event: host side of the visual event layer (map_vis_event).
#[cfg(feature = "map-traversal")]
pub mod vis_event;
/// Smooth indoor/outdoor exterior weather masking for enclosed roofs and level transitions.
#[cfg(feature = "map-viewer")]
pub mod weather_mask;
/// particles: particle GPU core on the prewarm thread (hand-over).
pub mod particles;
/// startgate: grass and foliage in the start gate.
#[cfg(feature = "gpu")]
pub mod startgate;
/// world_time (step 4): active game seconds and the 60 Hz world tick fractions (map_particles placement frames).
#[cfg(feature = "map-particles")]
pub mod world_time;
/// rof (step 4): `--start-map river-of-flame` / Chaos Sanctuary start (LvlWarp arrival, star centre).
pub mod rof;
/// generated (step 4): the 908 generated-world source (window producer, hybrid runtime, plan collision).
#[cfg(feature = "map-viewer")]
pub mod generated;
#[cfg(feature = "map-viewer")]
pub mod next_map_warm;
#[cfg(feature = "map-viewer")]
mod walk_grid_observation;
#[cfg(feature = "map-viewer")]
pub mod walk_pick_context;
/// height_layers (step 4c): the host's height-layer hooks of the world source (viewer + connected client: audio footsteps).
#[cfg(feature = "map-viewer")]
pub mod height_layers;
/// source (step 4c): the scene source (catalogue / generated windows, prepared cache, floor worker, residency).
#[cfg(feature = "map-viewer")]
pub mod source;
// step 5a: world-object leaves of the Scene core (same edits as step 4; camp keeps its #[path] children here).
/// camp (step 5a): Rogue Encampment lights and objects (fires, braziers, light-only records).
#[cfg(feature = "map-viewer")]
pub mod camp;
/// campfire (step 5a): EnvEffect object modes: bonfire period of day and its timed re-check.
#[cfg(feature = "map-viewer")]
pub mod campfire;
/// lava (step 5a): the original LavaMaterial pass host.
#[cfg(feature = "map-viewer")]
pub mod lava;
/// glass: the original GlassMaterial pass host (object / item glass).
#[cfg(feature = "map-viewer")]
pub mod glass;
/// lava_fx (step 5a): River of Flame lava effect programs in the particle catalogue.
#[cfg(feature = "map-viewer")]
pub mod lava_fx;
/// Placed particle programs outside the start catalogue, packed on first placement.
#[cfg(feature = "map-viewer")]
pub mod late_fx;
/// early_vegetation (step 5a): window-independent grass / foliage start work at the grass domain (pretrans).
#[cfg(feature = "map-viewer")]
pub mod early_vegetation;
// step 5b: host-process pieces of the Scene core.
/// stop (step 5b): graceful stop request (--stop-file / D2R_STOP_FILE), moved unchanged.
pub mod stop;
// step 5d-1: the Scene core's leaves (same edits as step 4; host calls through scene_hooks).
/// sr (step 5d-1): DLSS Super Resolution (dlss; NGX only with dlss-sr).
#[cfg(feature = "map-viewer")]
pub mod sr;
/// gameplay_nr (step 5d-1): gameplay NR scene inputs and camera history (NR itself stays with the host).
#[cfg(feature = "map-viewer")]
pub mod gameplay_nr;
/// decal_blood (step 5d-1): blood decal records of the cast program (decals input).
#[cfg(feature = "map-viewer")]
pub mod decal_blood;
/// decals (step 5d-1): terrain decals of the frame (monster decal).
#[cfg(feature = "map-viewer")]
pub mod decals;
/// receives_decals: preset `DecalDefinitionComponent` decals on resident world terrain.
#[cfg(feature = "map-viewer")]
pub mod preset_decals;
pub mod preset_table;
/// load (step 5d-1): the avatar and monster loads beside the scene setup (pretrans).
#[cfg(feature = "map-viewer")]
pub mod load;
// step 5d-2: the Scene core (the viewer's Scene derefs to it; host calls through scene_hooks).
/// scene (step 5d-2): the world scene: upload, bind, evict, stage, encode and the frame.
#[cfg(feature = "map-viewer")]
pub mod scene;
/// Live output resize of the world scene (port of the viewer's WM1 resize).
#[cfg(feature = "map-viewer")]
pub mod resize;
#[cfg(feature = "map-viewer")]
pub mod app_device;
#[cfg(feature = "map-viewer")]
mod scene_loads;
#[cfg(feature = "map-viewer")]
mod connected_hero;
pub mod floor_physics; // Bridge decks in the floor map
/// The front-end 3D stages of the realm screens (character create / select heroes).
#[cfg(feature = "map-viewer")]
pub mod frontend;
// step 5e: the camera rig and window demand of a world host, with the free-fly feel it steps.
/// flycam (step 5e): free-fly camera feel (AUTHORED speed by clearance, ramp, tap step, wheel, keys).
pub mod flycam;
/// rig (step 5e): camera rig (gameplay framing, free fly, chase), window demand classes, horizon, ramp.
#[cfg(feature = "map-viewer")]
pub mod rig;
// step 6: the world host of the parity client (WorldFrameHost over the Scene core, the source and the rig).
#[cfg(feature = "map-viewer")]
mod terrain;
/// walk_target: the ground subtile under a Walk click (client only).
#[cfg(feature = "map-viewer")]
mod walk_target;
/// The cast script's walk-out route over the plan collision (client only).
#[cfg(feature = "map-viewer")]
pub mod walk_route;
/// client (step 6): `WorldScene`, the viewer's normal start and frame driver for a server-driven client.
#[cfg(feature = "map-viewer")]
pub mod client;
/// HD particle effects of server-spawned objects (the town portal).
#[cfg(feature = "map-viewer")]
pub mod object_fx;
#[cfg(feature = "map-viewer")]
pub mod item_gleam;
/// Roof / FadeTarget parts left out while the focus is inside their house.
#[cfg(feature = "map-viewer")]
pub mod roof_fade;
/// The hovered warp's HD room-tile light (`data/hd/roomtiles/<LvlWarp name>.json`).
#[cfg(feature = "map-viewer")]
pub mod warp_light;
/// The passes of the original roof fade rows (layer depth, weighted colour + resolve, ghost dither).
#[cfg(feature = "map-viewer")]
pub mod roof_ghost;
/// The spot shadow pass of the in-world shadowCaster spots.
#[cfg(feature = "map-viewer")]
pub mod world_spot_shadow;
/// Gameplay world DetailNormalMaterial (Act I/III/V cliffs & walls) + StandardBlend (Act II adobe houses).
#[cfg(feature = "map-viewer")]
pub mod world_extra_materials;
/// Client-side ambient map critters from installed levels.txt `cmon1..4`/`cpct1..4`.
#[cfg(feature = "map-viewer")]
pub mod ambient_critters;
/// Live classic Diablo II 2D legacy world renderer and GPU presentation host (`G` toggle).
#[cfg(feature = "map-viewer")]
pub mod legacy;
