//! Original-function outdoor layout generation for the endless Blood Moor land.
//!
//! D2MOO-derived DRLG outdoor generator (MIT; Copyright (c) 2020-2025 The Phrozen Keep community. See NOTICE.md). Original game data
//! is read at runtime through [`d2r_assets::source::AssetSource`]; only D2Common code
//! constant tables are compiled in ([`d2moo_tables`]). The two-neighbour topology and the
//! piece-selection rules are AUTHORED inputs, kept separate from the original functions.
//!
//! * [`layout`]: tables, [`layout::generate_piece`], JSON types, Python-compatible hash.
//! * [`piece`]: land stable seeds, port extraction/validation and attempt loop.
//! * [`assembly`]: piece layout -> HD preset/cluster/prefab placements (908 owner).
//! * [`assembled`]: typed, `Arc`-shared piece assembly (928b).
//! * [`world`]: unbounded piece corridor and background producer (908 owner).
//! * [`floors`]: step F floor identities and floor mask records per piece (908).
//! * [`model_import`]: original `.model` -> source model catalog entries (908).

pub mod assembled;
pub mod assembly;
pub mod buffers;
pub mod floors;
pub mod ground;
pub mod hybrid;
pub mod collision;
pub mod wall2_regions; // fade: classic Wall2 occlusion regions for the HD WallTransparency fade
pub mod special_tiles; // Preset floor variant picks (specialTilePicks)
pub mod floor_writer_room; // Floor mask writer input after the room tile build
pub mod stamps;
pub mod ring_records;
pub mod terrain_cache;
pub mod window_packets;
pub mod stream_source;
pub mod piece_environment;
pub mod piece_vfx;
pub mod piece_decals; // receives_decals: preset DecalDefinitionComponent entities of a piece
pub mod piece_reflections;
pub mod window_producer;
mod floor_dump; // grassref hook: diagnostic CB7 floor-word dump
pub mod game_frame; // terrain composite in the act tile frame (D2R_GAME_FRAME=0 = plan frame)
pub mod stamp_order; // grassref hook: stamp selector visit order (newest first, D2R_STAMP_ORDER=forward = previous)
pub mod game_ring; // grassref GR1: game terrain ring; its session anchor (last reset origin) sets the window ring phase (D2R_RING_ANCHOR=0 off)
pub mod model_import;
pub mod object_pose;
pub mod skin_source;
pub mod object_anim; // Per-mode object (door) poses on the clip clock
pub mod automap; // In-game overlay map cells and room reveal
mod d2moo_tables;
mod drlg_outdoor;
mod drlg_tilesub;
mod ds1;
mod excel;
pub mod layout;
pub mod outdoor_official;
pub mod piece;
pub(crate) mod seed;
pub mod seed_pairing;
pub mod seed_world;
pub mod variation_source;
pub mod maze;
pub mod acts;
pub mod warps;
pub mod entrance; // Entrance warp of a generated level and the play start beside it
pub mod world;
