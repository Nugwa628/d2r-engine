//! Original-asset renderer on direct wgpu: the world host (world_host) and the modules that read it.
//! Every layer below it (d2r-render-core up to d2r-render-skills) is re-exported here, so
//! `d2r_render::<module>` paths keep working.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;

pub use d2r_legacy;
pub use d2r_render_skills::*;

#[cfg(feature = "map-scene")]
pub mod map_clutter_draw;
/// Clutter placement record read-back (diagnostic, off unless `D2R_CLUTREC` names a directory).
pub mod clutter_rec_dump;

#[cfg(feature = "map-traversal")]
pub mod map_grass;

// 908: per-piece environment/VFX/object effects/reflective planes for generated windows (CPU).
#[cfg(feature = "map-viewer")]
pub mod map_pieces;

pub mod stage_policy; // Front-end stage host policies (off unless the stage opens)

#[cfg(feature = "map-viewer")]
pub mod terrain_decals;

// world: the world frame host trait (names the world host's scene) and its host trait objects; re-exported at
// world_frame, object_pick::actors and ground_actors.
#[cfg(feature = "gpu")]
pub mod world_frame_host;

// world step 3 (monster): world-frame host modules moved from the d2r-es viewer (submit, prewarm order,
// refusals, caster wait, visual events, particle prewarm, start gate); each gated as its engine dependencies.
pub mod world_host;

// crates/world-host shadows: core modules re-exported with the world-host items that used to live in them.
/// `world_frame` plus the world frame host trait (world_frame_host).
pub mod world_frame {
    pub use d2r_render_skills::world_frame::*;
    #[cfg(feature = "gpu")]
    pub use crate::world_frame_host::WorldFrameHost;
}
#[cfg(feature = "map-shadow")]
pub mod object_pick {
    pub use d2r_render_skills::object_pick::*;
    /// `object_pick::actors` plus its world frame host trait.
    pub mod actors {
        pub use d2r_render_skills::object_pick::actors::*;
        pub use crate::world_frame_host::ObjectWorldHost;
    }
}
/// `ground_actors` plus its world frame host trait.
#[cfg(feature = "map-viewer")]
pub mod ground_actors {
    pub use d2r_render_skills::ground_actors::*;
    pub use crate::world_frame_host::GroundWorldHost;
}
/// `footprint` plus the footprint-only mini scene (reads the world host scene).
#[cfg(feature = "map-viewer")]
pub mod footprint {
    pub use d2r_render_skills::footprint::*;
    /// The footprint-only mini scene (root 2026-11-29): `bin/client-footprint --mini`.
    #[cfg(feature = "map-viewer")]
    pub mod mini;
}

// The client-monster-sq GPU harness, also run from the lib test binary (the VPS builder ships test binaries, not
// engine bins): `D2R_SQ_GPU=<installed root>|<out dir> <test exe> sq_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
extern crate self as d2r_render;
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-monster-sq.rs"]
mod sq_gpu_harness;
// The client-stomp GPU harness (Siege Beast Stomp, rider, death), from the lib test binary:
// `D2R_STOMP_GPU=<installed root>|<out dir> <test exe> stomp_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-stomp.rs"]
mod stomp_gpu_harness;

// mesh_layers: the client-mesh-layers GPU harness, also run from the lib test binary:
// `D2R_LAYERS_GPU=<installed root>|<out dir> D2R_MESH_LAYERS_TRACE=1 <test exe> layers_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-mesh-layers.rs"]
mod layers_gpu_harness;

// The client-cast-overlay GPU harness, also run from the lib test binary:
// `D2R_CO_GPU=<installed root>|<out dir> <test exe> castoverlay_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-cast-overlay.rs"]
mod castoverlay_gpu_harness;

// The client-doors GPU harness (doors, shrines, portals, town portal ages), also run from the lib test binary:
// `D2R_DOORS_GPU=<installed root>|<out dir>|<part> <test exe> doors_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-doors.rs"]
mod doors_gpu_harness;

// The client-vr-hands GPU harness (VR hand, finger and arm layer videos per class), from the lib test
// binary: `D2R_VRHANDS_GPU=<installed root>|<out dir>|<class>[|<parts>] <test exe> vrhands_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-vr-hands.rs"]
mod vrhands_gpu_harness;

// vrphase3 1212: the client-vr GPU harness (first-person stereo from replayed VR input), from the lib test binary:
// `D2R_VR_GPU=<installed root>|<out dir>|<classes>[|<held classes>[|openxr]] <test exe> vr_gpu_harness --ignored --exact --nocapture`.
#[cfg(all(test, feature = "map-viewer"))]
#[allow(dead_code)]
#[path = "bin/client-vr.rs"]
mod vr_gpu_harness;

// grass_clutter: the clutter bind-group sampler test (it also checks map_clutter_draw's sampler choice).
#[cfg(all(test, feature = "iridia-adapter"))]
#[path = "clutter_translate_world_tests.rs"]
mod clutter_translate_world_tests;

// Direct's end-to-end CPU test (it also binds the world host's object and camp programs).
#[cfg(all(test, feature = "map-viewer"))]
#[path = "prepared/packaging/direct_world_tests.rs"]
mod direct_world_tests;
