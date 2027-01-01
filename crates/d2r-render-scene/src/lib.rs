//! d2r-render-scene: foliage, grass, clutter, water, lava, reflections and the decal and shadow receivers.
//! Re-exports `d2r_render_actor`, so every lower module is reachable here and in `d2r_render`.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
pub use d2r_render_actor::*;
pub mod world_host {
    /// extent (step 5b): output extent (923 / ui) and the host's scene (render) extent.
    #[cfg(feature = "map-traversal")]
    pub mod extent;
}
#[cfg(feature = "map-foliage")]
pub mod dynoff; // Foliage per-draw constant buffers through dynamic offsets (PF3 cut)
/// parts B1.2a: Standard rows from the GPU asset cache.
#[cfg(feature = "map-traversal")]
pub mod map_instances;
#[cfg(feature = "map-viewer")]
pub mod foliage_pipes; // The scene's foliage pipelines created on the pair threads
#[cfg(feature = "map-particles")]
#[path = "map_particles/decals.rs"]
pub mod map_particle_decals;
#[cfg(feature = "map-reflections")]
pub mod map_reflections;
#[cfg(feature = "map-foliage")]
pub mod map_foliage;
/// Cells of a foliage window and the wind bound they are culled with.
#[cfg(feature = "map-foliage")]
pub mod map_foliage_cells;
#[cfg(feature = "map-foliage")]
pub mod map_foliage_gpu;
// Original foliage key-4 prepass + key-1 opaque pass (switches build with map-foliage).
#[cfg(feature = "map-foliage")]
pub mod map_foliage_opaque;
// light1124: original foliage shadow casters (switch builds with map-foliage; passes with map-scene + map-shadow).
#[cfg(feature = "map-foliage")]
pub mod map_foliage_shadow;
// Foliage shadow receiver (t39 + PS b10 receiver rows; D2R_FOLIAGE_SHADOW=0 off).
#[cfg(feature = "map-foliage")]
pub mod map_foliage_receiver;
/// parts B1.0: what a Foliage window binds, apart from its route (packet / instances).
#[cfg(feature = "map-foliage")]
pub mod map_bind_input_foliage;
#[cfg(feature = "gpu")]
pub mod map_grass;
#[cfg(all(test, feature = "gpu"))]
mod outline_metadata;
#[cfg(feature = "gpu")]
pub mod map_grass_placement;
#[cfg(feature = "gpu")]
pub mod map_grass_draw;
#[cfg(feature = "iridia-adapter")]
pub mod clutter_translate;
#[cfg(all(feature = "map-traversal", feature = "iridia-adapter"))]
pub mod map_clutter;
#[cfg(feature = "map-scene")]
pub mod map_foliage_stream;
#[cfg(all(feature = "map-traversal", feature = "map-shadow"))]
pub mod map_binder;
#[cfg(all(feature = "map-traversal", feature = "map-shadow", feature = "iridia-adapter"))]
pub mod prop_receiver; // In-world Standard props receive the directional shadows
#[cfg(all(feature = "map-traversal", feature = "map-shadow", feature = "iridia-adapter"))]
pub mod model_decals; // receives_decals (preset-decals-model-receiver): in-world Standard props receive the decals
#[cfg(all(feature = "map-traversal", feature = "map-shadow"))]
pub mod map_alpha_threshold;
#[cfg(all(feature = "map-traversal", feature = "map-shadow"))]
pub mod map_grunge;
#[cfg(feature = "map-shadow")]
pub mod map_decal_receiver;
// The original water pass (vs_water_v/ps_water_p, fluid t11) of the generated map.
#[cfg(feature = "map-viewer")]
pub mod map_water;
#[cfg(feature = "map-viewer")]
pub mod map_lava; // The original LavaMaterial pass
#[cfg(feature = "map-viewer")]
pub mod map_glass; // The original GlassMaterial pass (object / item glass)
#[cfg(feature = "map-viewer")]
pub mod map_glass_env; // The map environment GlassMaterial placements (drawn by the glass pass)
#[cfg(feature = "map-viewer")]
pub mod map_detail_normal;
#[cfg(feature = "map-viewer")]
pub mod map_standard_blend;
#[cfg(feature = "map-viewer")]
pub mod forward_bounds; // L18map: forward-pass placement extents per owner window
#[cfg(feature = "map-viewer")]
pub mod forward_view;
#[cfg(all(feature = "map-traversal", feature = "map-shadow"))]
pub mod alpha_ghost;
#[cfg(feature = "map-foliage")]
pub mod foliage_ghost;
