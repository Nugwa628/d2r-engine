//! ui: in-game overlay UI built from the game's own 2D UI assets, fonts and layouts
//! (pause menu, options window, widget framework). See `wiki/Technical/Overlay UI.md`.
pub mod assets;
pub mod dc6_sheet;
mod town_portal_badge;
mod title_crystal;
pub mod bestiary; // The Bestiary page
pub mod cinematic_chrome;
pub mod audio;
pub mod credits;
pub mod advanced_stats_panel;
pub mod bindings;
pub mod belt_panel;
pub mod character_panel;
pub mod character_tooltips;
pub mod chronicle;
pub mod item_tooltip;
pub mod item_stat_lines; // classes: item tooltip property lines from decoded stat lists
pub mod merchant_prices; // classes: classic table-driven merchant prices (computed, not quotes)
pub mod item_title; // Item description title colours (name and base line)
pub mod ground_labels; // automap: ground item name labels and the Show Items key (installed TooltipStyle)
pub mod draw;
pub mod frontend; // The realm screens (character select / create, lobby) from the installed layouts
pub mod hud;
pub mod hand_cursor; // The HD hand cursor (moved from map-viewer)
pub mod loading_logo; // The LoadingScreen logo group (moved from map-viewer loadscreen)
pub mod hireling_panel;
pub mod hireables_panel; // The hireling's party frame (hireablespanelhd.json)
pub mod party_panel; // The multiplayer Party screen (partypanelhd.json)
pub mod inventory;
pub mod inventory_layout;
pub mod mods_panel;
pub mod monster_target;
pub mod npc_dialog_panel; // Installed NPC menu and scrolling speech.
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod jsonc;
pub mod layout;
pub mod legacy_assets;
pub mod legacy_cursor;
pub mod legacy_hud;
pub mod legacy_panels;
pub mod legacy_overlay;
pub mod playtest_hud;
pub mod options;
pub mod overlay;
pub mod panel_slots; // ui: side panel slot closure rules from the installed HD panel places
pub mod pause;
pub mod quest_log_panel;
mod read_ahead;
pub mod quest_speech_panel; // The Quest Log dialogue replay (questlogspeechpanelhd.json)
pub mod quest_select; // Quest Log socket gems and the selected quest outline
pub mod waypoints_panel; // ui: gameplay waypoint destination list (waypointspanel*hd.json)
pub mod skill_binds; // OP5: the HUD row of bound skills (hudpanelhd.json SkillBindTemplate)
pub mod skill_tree_panel;
pub mod stash_panel;
pub mod stash_tabs; // Shared / Gems / Materials / Runes stash tabs behind a server capability
pub mod horadric_cube_panel; // Horadric Cube panel and host-armed requests
pub mod style;
pub mod text;
pub mod text_hud; // The AUTHORED text HUD shared by the viewer and d2r-client
pub mod ui;
pub mod vendor_panel; // ui: NPC merchant shop panel (vendorpanellayouthd.json), typed buy / sell / repair requests
pub mod mod_hud;
pub mod mod_panel;
pub mod search_list;
pub mod inventory_tabs;
pub mod stat_book;
pub mod ref_panel;
