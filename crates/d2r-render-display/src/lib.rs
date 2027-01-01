//! d2r-render-display: the display and post chain.
//! Re-exports `d2r_render_map`, so every lower module is reachable here and in `d2r_render`.
// pretrans: the GPL translator crates are never linked; their API names resolve to the GPL-free
// client, which runs each translation in dxbc-shader-translator.exe.
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_shader_iridia;
#[cfg(feature = "shader-client")]
extern crate d2r_shader_client as d2r_iridia_terrain;
pub use d2r_render_map::*;
#[cfg(feature = "gpu")]
pub mod display;
/// Faster lossless PNG settings for frame dumps (same decoded pixels).
pub mod dump_png;
pub mod card_lost;
#[cfg(feature = "map-display")]
pub mod final_direct;
#[cfg(all(feature = "map-display", windows))]
pub mod loss; // Part O device loss block (removed reason, VRAM segments, commit)
/// DXGI device-loss diagnostics are unavailable on other platforms.
#[cfg(all(feature = "map-display", not(windows)))]
pub mod loss {
    pub fn prepare(_: &wgpu::Device, _: u32, _: u32) {}
    pub fn note(_: &str) {}
    pub fn removed_name(_: u32) -> &'static str { "unknown" }
    pub fn process_commit() -> Option<(f64, f64)> { None }
    pub fn take_lines() -> Vec<String> { Vec::new() }
    pub fn removed_reason() -> Option<u32> { None }
    pub fn record() -> Vec<String> { Vec::new() }
    pub fn block(_: &str) {}
}
#[cfg(feature = "map-display")]
pub mod map_display;
/// perf OP4: Brightness (GammaHD) and Color Blind rows of the LUT_COMBINE1 constant block, live.
#[cfg(feature = "gpu")]
pub mod display_calibration;
/// perf OP4: the composed-layer colour correction (host form of the original ps_compose_p; UI layer + compose pass).
#[cfg(feature = "gpu")]
pub mod display_compose;
/// perf OP4: format-aware capture of the presented frame (linear FP16 -> RGBA8 for dumps and recording; SDR untouched)
#[cfg(feature = "gpu")]
pub mod display_capture;
/// perf OP4: the original HDR output stage (scRGB swap-chain negotiation, luminance inputs, encoding), gated
#[cfg(feature = "gpu")]
pub mod display_hdr;
/// Resolution scaling, resize safety guards, and display state preservation across resizes.
#[cfg(feature = "gpu")]
pub mod display_scale;
// 907: DLSS Neural Rendering (NGX feature 18) on streamed-map display frames; optional, Windows/DX12.
#[cfg(feature = "dlss-nr")]
pub mod map_nr;
/// Original atmosphere apply pass (896) between bloom and tonemap.
#[cfg(feature = "map-atmosphere")]
pub mod map_atmosphere;
#[cfg(feature = "map-atmosphere")]
pub mod map_smaa;
#[cfg(feature = "map-atmosphere")]
pub mod map_assao;

// Tests of lower modules that also use the display chain.
#[cfg(test)]
mod camera_tests;
#[cfg(all(test, feature = "gpu"))]
mod formats_tests;
#[cfg(all(test, feature = "map-traversal"))]
mod map_environment_fog_tests;
#[cfg(all(test, feature = "map-shadow"))]
mod map_shadows_depth_tests;
