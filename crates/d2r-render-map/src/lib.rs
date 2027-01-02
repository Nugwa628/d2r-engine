//! d2r-render-map: terrain, standard props, shadows, environment, lights and streaming.
//! Re-exports `d2r_render_core`, so every lower module is reachable here and in `d2r_render`.
// pretrans: the GPL translator crates are never linked; their API names resolve to the GPL-free
// client, which runs each translation in dxbc-shader-translator.exe.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
pub use d2r_render_core::*;
#[cfg(feature = "gpu")]
mod background_inverse;
pub mod background_scene_inputs;
#[cfg(feature = "iridia-adapter")]
pub mod background_iridia;
#[cfg(feature = "gpu")]
pub mod map_streaming_gpu;
// parts B1.1: GPU asset cache by game path (file -> staging -> VRAM); test binary only.
#[cfg(feature = "gpu")]
pub mod map_assets;
pub mod pairfirst; // Foliage pair before the grass_clutter setup on the facts worker (cold-start peak)
#[cfg(feature = "gpu")]
pub mod map_draw;
#[cfg(any(feature = "map-display", all(windows, feature = "iridia-adapter"), all(test, feature = "gpu")))]
mod dxc;
/// Precise-stage consumer (882): SPIR-V/HLSL payloads only, never WGSL.
#[cfg(feature = "gpu")]
pub mod precise_stage;
#[cfg(feature = "map-traversal")]
pub mod map_terrain;
#[cfg(feature = "gpu")]
pub mod scene_marks;
#[cfg(feature = "map-traversal")]
pub mod standard_cutout;
pub mod standard_instanced;
#[cfg(feature = "map-traversal")]
pub mod depth_copy;
#[cfg(feature = "map-traversal")]
pub mod map_atorder; // parts atorder (AT prepass order switch, terrain depth test)
#[cfg(feature = "map-shadow")]
pub mod map_shadows;
#[cfg(feature = "map-traversal")]
pub mod map_standard;
pub mod map_roof_fade; // FadeTarget records, box writer, pass rewrite (CPU)
/// parts B1.0: what a Standard window binds, apart from its route (packet / instances).
#[cfg(feature = "map-traversal")]
pub mod map_bind_input;
#[cfg(feature = "map-traversal")]
pub mod map_environment;
#[cfg(feature = "map-traversal")]
pub mod map_vis_event;
#[cfg(any(feature = "gpu", feature = "map-foliage"))] // with map_lights, which it extends
pub mod spot_lights; // Authored spot lights of the front-end stages
#[cfg(feature = "iridia-adapter")]
pub mod grass_translate;
#[cfg(feature = "iridia-adapter")]
pub mod resolve_translate;
#[cfg(feature = "iridia-adapter")]
pub mod standard_translate;
#[cfg(feature = "iridia-adapter")]
pub mod alpha_threshold;
// Floor decals skip unit pixels (host form of the original floor decal stencil test).
#[cfg(feature = "map-shadow")]
pub mod map_grunge_mask;
/// 908: original terrain cache CS on the GPU (producer `TerrainCompute`; SDK DXC -Od route).
#[cfg(feature = "map-display")]
pub mod terrain_cache_compute;
/// Terrain cache CS as DXIL for a passthrough pipeline on the render device.
#[cfg(all(feature = "map-display", windows))]
pub mod terrain_dxil;
/// Iridia lifts as prepared entries (terrain-cache CS; loaded with fallback to the lift).
#[cfg(feature = "map-display")]
pub mod lift;
// Pure CPU; grass (gpu) and the foliage bind (map-foliage) read its capacity.
#[cfg(any(feature = "gpu", feature = "map-foliage"))]
pub mod map_lights;
#[cfg(feature = "map-shadow")]
pub mod decal_arrays;
// The gameplay linear-depth range follows the host on-foot zoom (HOST, D2R_ZOOM_DEPTH_RANGE=0 off).
// Gated like map_terrain, whose depth range it reads; every user is behind a feature that implies map-traversal.
#[cfg(feature = "map-traversal")]
pub mod zoom_depth;
// witness ITEM B: player light input radius (charstats 13 + stat 89, cap 18; D2R_PLAYER_LIGHT_RANGE=0 off).
pub mod player_light;
#[cfg(feature = "gpu")]
pub mod standard_rock_component;
pub mod prepared {
    pub use d2r_render_core::prepared::*;
    #[cfg(all(feature = "map-display", windows))]
    pub mod dxil;
}
