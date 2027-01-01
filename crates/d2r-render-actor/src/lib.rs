//! d2r-render-actor: actors (skinning, hair, actor shadows, picking and the run-cast state).
//! Re-exports `d2r_render_display`, so every lower module is reachable here and in `d2r_render`.
// pretrans: the GPL translator crates are never linked; their API names resolve to the GPL-free
// client, which runs each translation in dxbc-shader-translator.exe.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
pub use d2r_render_display::*;
pub mod actor_mips;
// diablo actor, hair and caster: they use actor_prepare, actor_program_inputs
// and map_shadows, which map-shadow enables (map-shadow implies map-traversal).
#[cfg(feature = "map-shadow")]
pub mod map_actor;
#[cfg(feature = "map-shadow")]
pub mod map_hair;
// Hover inputs of HD objects drawn by map_actor::ModelInstances (drawn raw20 bounds, exact hit);
// its world-frame actor set (actors) is mounted by world_frame.
#[cfg(feature = "map-shadow")]
pub mod object_pick;
pub mod mesh_layers;
#[cfg(feature = "map-traversal")]
pub mod shared_bank; // hitch: crowd cut 1 (one frame bank per donor)
#[cfg(feature = "map-shadow")]
pub mod palette_pack; // hitch: crowd cut 4 (one key-4 palette buffer per unit)
#[cfg(feature = "map-shadow")]
pub mod palette_ahead; // The palettes of a posed unit packed on the pose worker
#[cfg(feature = "map-shadow")]
pub mod views_ahead;
#[cfg(feature = "map-shadow")]
pub mod actor_prepare_cache; // Player hair/skin preparations on disk (B12)
#[cfg(feature = "map-shadow")]
pub mod map_actor_shadow;
#[cfg(feature = "map-shadow")]
pub mod map_velocity; // Original player velocity draws while DLSS SR runs
// runcast: Sorceress casts while running (run lower body + cast upper body).
#[cfg(feature = "map-shadow")]
pub mod runcast;
pub mod xr; // VR hand, finger and arm layer
#[cfg(feature = "map-shadow")]
pub mod spot_shadow; // Receivers of the front-end spot shadow pass
#[cfg(feature = "map-shadow")]
pub mod fur_shared; // The heroes' shared hair state created off the frame thread
#[cfg(feature = "map-shadow")]
pub mod caster_shared; // The player casters' shared part once per device, off the frame thread
// The player hair weighted pass 0x2 + transparent resolve (uses the particle resolve type).
#[cfg(feature = "map-shadow")]
pub mod map_hair_weighted;
#[cfg(feature = "gpu")]
pub mod weighted_frame;
// The original skin program (ActorSkin152) and its lookup compute; off by default.
#[cfg(feature = "map-shadow")]
pub mod map_skin;
#[cfg(feature = "map-shadow")]
pub mod warlock_gpu;
#[cfg(feature = "map-shadow")]
pub mod map_zombie_surface;
#[cfg(feature = "map-shadow")]
pub mod map_ghostly;
// The original player light inputs (mask 5, CB1 set 1, character adjustment).
#[cfg(feature = "map-shadow")]
pub mod map_player;
// The connected hero's walk / run / neutral mode and clip rate.
pub mod locomotion;
pub mod heading64; // The 64-step drawn facing
pub mod equipment_layer;
pub mod ragdoll;
pub mod spell_pose;
#[cfg(feature = "map-particles")]
pub mod map_particles {
    pub mod pair_cache; // prep P4: particle pair preparations on disk
    pub mod weighted;
    pub use weighted::{HEIGHT, WIDTH};
}
#[cfg(feature = "map-shadow")]
pub mod ground_item {
    pub mod pick;
}
