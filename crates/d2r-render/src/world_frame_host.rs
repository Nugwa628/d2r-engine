//! world: the world frame host trait and the host trait objects built on it, moved unchanged from
//! `world_frame` (`WorldFrameHost`), `object_pick::actors` (`ObjectWorldHost`) and
//! `ground_actors` (`GroundWorldHost`), which re-export them. The trait names the world host's scene
//! (`bestiary_scene`), so it sits beside the world host rather than below it.
use crate::world_frame::*;

/// What the last frame's view still lacked: on-screen windows of the camera's draw test whose ground is not drawn.
/// [`WorldFrameHost::resident`] counts only catalogued windows as missing, so a frame can be resident while
/// on-screen windows are still being produced (black ground in view until they arrive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewPending {
    /// Catalogued on-screen windows whose terrain is not bound (not failed).
    pub holes: usize,
    /// On-screen windows of the latest demand that are not in the catalogue yet (producible, not given up).
    pub awaited: usize,
    /// On-screen windows with terrain bound and their Standard models, grass or foliage still pending.
    pub parts: [usize; 3],
}

impl ViewPending {
    /// No terrain missing in view: every on-screen window is catalogued and its terrain is drawn.
    pub fn terrain_complete(&self) -> bool {
        self.holes == 0 && self.awaited == 0
    }
}

/// The callable world frame (one per process; driven from one thread).
pub trait WorldFrameHost {
    /// Supply confirmed Terror Zone membership before each frame, including after a scene change.
    fn set_terrorized(&mut self, _confirmed: bool) {}

    /// Live output resize, called once per frame before `frame` with no surface texture
    /// acquired. `want`: the output extent the window asks for (None: keep the current one). When the scene targets
    /// for it are ready, the host waits for its queue and calls `configure(device, extent)` to reconfigure the
    /// surface, then installs the targets between two frames (no loading frame). Default: [`ResizeOutput::Unsupported`].
    fn resize_output(
        &mut self,
        _want: Option<[u32; 2]>,
        _configure: &mut dyn FnMut(&wgpu::Device, [u32; 2]) -> Result<(), String>,
    ) -> ResizeOutput {
        ResizeOutput::Unsupported
    }

    /// Queue the confirmed missile. None clears packet-owned missile effects.
    fn revealed_missile(&mut self, _wall: Option<RevealedMissile>) {}

    /// The world device: the client creates its surface from the instance and draws its UI with the device.
    fn device(&self) -> (&wgpu::Instance, &wgpu::Device, &wgpu::Queue);
    /// HD ground height at (x, z) where a resident window covers it.
    fn ground(&self, x: f32, z: f32) -> Option<f32>;
    /// The server player's HD ground position; the first call enters the original gameplay framing.
    fn set_focus(&mut self, xz: [f32; 2]);
    /// Local actor in act HD, or no current placement.
    fn set_local_hero(&mut self, _hero: Option<LocalHero>) {}
    /// The confirmed local placement jumped. Do not join the old and new particle poses.
    fn break_local_particle_trails(&mut self) {}
    /// The HUD assignment accompanying this draw input, including during open-thread priming.
    fn set_assigned_local_hero(&mut self, hero: Option<LocalHero>, _owner: Option<(u32, u64)>) {
        self.set_local_hero(hero);
    }
    /// Supply fresh confirmation before each fitted sample. Send None immediately on release,
    /// discontinuity or session retirement, including transitions between two drawn frames.
    fn set_local_ground(&mut self, _ground: Option<LocalGroundFrame>) {}
    /// The local hero's locomotion mode and clip rate this frame (None = Neutral at the clip timing).
    fn set_local_motion(&mut self, _motion: Option<crate::locomotion::HeroMotion>) {}
    /// Every other player unit to draw this frame (an absent id retires its actor).
    fn set_other_players(&mut self, _players: Vec<OtherPlayer>) {}
    /// The local player's worn items (items.txt code, body location `head` / `tors` / `rarm` / `larm`):
    /// the hero wears them and casts in their weapon family. None: unknown (the hero draws as before).
    fn set_local_worn(&mut self, _worn: Option<Vec<(String, String)>>) {}
    /// Whether a local action can use the current hand slots on the sampled actor.
    /// Hosts without asynchronous actor replacement keep their immediate dispatch.
    fn local_action_hands_ready(&self, _player: u32, _class: u8, _worn: &[(String, String)]) -> bool { true }
    /// The local player's life when it is not alive (d2r-client `MovementView::life`): Death plays the
    /// death clip once (dying), Dead holds the dead clip (dead, resurrecting). None: alive. Drawn by the other player
    /// path (the dressed hero); the avatar path ignores it.
    fn set_local_down(&mut self, _down: Option<OtherPlayerPose>) {}
    /// The worn colour inputs of the drawn players (unit id -> (body location, the item's
    /// quality, set / unique row, affixes, automagic, first socket child)): their items and armor parts draw coloured.
    #[cfg(feature = "map-shadow")]
    fn set_worn_colours(&mut self, _colours: std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, crate::equip::colour::ColourItem)>>>) {}
    /// (players given, actors staged) in the last frame.
    fn other_players_drawn(&self) -> [usize; 2] { [0; 2] }
    /// Loads the monster renderer for the classes the host may receive, once, before the first frame.
    fn install_monsters(&mut self, kinds: &[WorldKind], ring_units: u32) -> Result<MonsterInstall, String>;
    /// Whether the windows around the focus were resident in the last frame (load screen until then). Residency is
    /// measured by a frame: keep calling `frame` while this is false, and show the load screen over its image.
    fn resident(&self) -> bool;
    /// What the last frame's view still lacked ([`ViewPending`]). The client keeps a world's first loading
    /// screen up until a frame lacks nothing of the terrain in view. Default: nothing pending.
    fn view_pending(&self) -> ViewPending {
        ViewPending::default()
    }
    /// Whether the current image has enough drawn terrain to show. This may
    /// remain true during streaming even when the frame has no interaction bounds.
    fn may_present(&self) -> bool {
        self.resident()
    }
    /// The supplier's unit commands since the last call, oldest first; once per frame before `frame` (module notes
    /// "Unit feed"). The units are drawn from the next `frame` on.
    fn feed_units(&mut self, commands: Vec<WorldUnitCommand>) -> UnitFeed;
    /// What the last frame drew and held of the fed units.
    fn unit_stage(&self) -> UnitStage;
    /// [`Self::external_bounds`] as server units tagged with the generation they were drawn as.
    fn unit_bounds(&self) -> Vec<UnitBounds> {
        UnitBounds::of_external(&self.external_bounds())
    }
    /// Steps the world clock and the camera, streams, stages and draws one frame, then calls `present`.
    fn frame(&mut self, present: &mut Present<'_>) -> Result<WorldFrame, String>;
    /// Connected host draw phase after the current unit and local avatar poses have been sampled.
    fn frame_with_unit_overlays(&mut self, present: &mut Present<'_>, _update: Option<&mut unit_overlay::OverlayUpdate<'_>>) -> Result<WorldFrame, String> {
        self.frame(present)
    }
    /// Confirmed Play visuals admitted alongside the ordered overlay and actor inputs.
    fn frame_with_warcry_recipients(
        &mut self,
        present: &mut Present<'_>,
        update: Option<&mut unit_overlay::OverlayUpdate<'_>>,
        _warcry: Option<warcry_recipients::Frame<'_>>,
        travel: Option<&mut Option<LocalWarCryTravel>>,
    ) -> Result<WorldFrame, String> {
        if let Some(travel) = travel {
            *travel = None;
        }
        self.frame_with_unit_overlays(present, update)
    }

    fn hide_warcry_recipients(&mut self) {}
    fn reset_warcry_recipients(&mut self) {}

    /// Lets the next frame return with its last commands open ([`Self::end_open`]). The caller then gives them to
    /// [`Self::hand_over`] together with its UI commands and its present. Default: every frame ends in `frame`.
    fn allow_late_end(&mut self, _allowed: bool) {}
    /// Whether the last frame still waits for [`Self::hand_over`].
    fn end_open(&self) -> bool {
        false
    }
    /// Submits the open frame, then `ui`, then runs `after`, all on the submit thread and in that order.
    fn hand_over(&mut self, _ui: wgpu::CommandEncoder, _after: Box<dyn FnOnce(&wgpu::Queue) + Send>) -> Result<(), String> {
        Err("this world host ends its frames itself".into())
    }
    /// Ends an open frame and waits until a handed-over one is presented.
    fn settle_end(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// How long the last handed-over `after` ran, in ms.
    fn late_after_ms(&self) -> f32 {
        0.0
    }

    /// What the display chain presents (`MapDisplay::display_presentation()` of the current
    /// chain). Read it after open and after every chain rebuild, and configure the surface from
    /// `display_hdr::host_surface(caps, display, presentation)`. The host asks for linear with
    /// `display_hdr::host_request` before open; without that call it is always `Sdr`.
    fn presentation(&self) -> crate::display_hdr::Presentation;
    /// View x projection of the last frame (row vectors), for hover and screen boxes.
    fn view_projection(&self) -> [f32; 16];

    /// Act subtiles at a rendered output pixel over resident player-walkable floor.
    fn walk_target(&self, _pixel: [f32; 2], _extent: [u32; 2]) -> Option<[u16; 2]> {
        None
    }
    /// Query with the frame and remote assignment from the same world draw.
    fn peer_overhead(&self, _frame: u64, _id: u32, _generation: u32) -> Option<PeerOverheadPixels> {
        None
    }

    /// Move the matching frame's diagnostic to the owner of the accepted world copy.
    fn take_body_inventory(&mut self, _frame: u64) -> Option<presented_bodies::FrameInventory> {
        None
    }

    /// Screen boxes (output pixels, y down) of the external units drawn in the last frame, by supplier key.
    fn external_bounds(&self) -> Vec<(u64, [f32; 4])>;

    /// Classic name anchors (bottom centre of the hover name box, output pixels, y down) of the external
    /// units drawn in the last frame, by supplier key (`Cows::external_name_anchors`). Default: none.
    fn external_name_anchors(&self) -> Vec<(u64, [f32; 2])> {
        Vec::new()
    }

    /// Posed hits at the cursor in the same frame and output extent as the bounds.
    fn external_cursor_hits(&self, _pixel: [f32; 2], _extent: [u32; 2]) -> Option<Vec<u64>> {
        None
    }

    /// Optional stamp of the current native frame. Invalidate before each frame and on close.
    #[cfg(feature = "map-shadow")]
    fn body_frame_stamp(&self) -> Option<ExternalBodyFrame> {
        None
    }

    /// Synchronously read this host's matching stage for the ordinary hover winner.
    /// Return the ticket actually used by the renderer with the geometry readout.
    #[cfg(feature = "map-shadow")]
    fn external_body_at(
        &self, _copied: ExternalBodyFrame, _supplier: u64, _guid: u32, _generation: u32, _pixel: [u32; 2],
    ) -> Option<(crate::map_cows::external_body::FrameTicket, crate::map_cows::external_body::Readout)> {
        None
    }

    /// Subtile on the drawn terrain, including cells where the player cannot stand.
    fn ground_target(&self, _pixel: [f32; 2], _extent: [u32; 2]) -> Option<[u16; 2]> {
        None
    }
    /// Screen boxes (output pixels, y down) of the other player units drawn in the last frame,
    /// by server unit id (`others::Others::bounds`). Default: none.
    fn other_bounds(&self) -> Vec<(u32, [f32; 4])> {
        Vec::new()
    }
    /// world level lifecycle (monster): closes this world so the next confirmed level can open in the same
    /// process ([`level_change`] `Reopen`). The caller drops its surface and every handle of this host's device
    /// first. The engine host drains the GPU, stops its producers, drops the scene with its held units, server
    /// objects and ground items, and forgets the process plan (`WorldScene::close`). Default: the host is dropped.
    fn close_world(self: Box<Self>) -> Result<(), String> {
        drop(self);
        Ok(())
    }
    /// The confirmed class of the local player (0x59 assignment, classic class id). The host
    /// loads that class's player avatar once, off the frame thread; until then nothing of the player is drawn.
    /// Default: this host draws no player.
    fn player_class(&mut self, class: u8) {
        let _ = class;
    }
    /// One cast of the local player, presented when the client sends its cast command (the
    /// server does not echo the caster's own cast; d2r-client `play::casts`). Mana, hits, states and placement
    /// stay the server's. The avatar plays the cast at its current server position toward `cast.target_xz`.
    /// Default: refused, this host draws no player.
    /// A connected cast and its known Faster Cast Rate for presentation.
    fn player_cast_with_fcr(&mut self, cast: PlayerCast, _fcr: Option<u32>, _held_fire_bolt: bool, _war_cry: Option<LocalWarCryOwner>) -> Result<(), String> {
        self.player_cast(cast)
    }

    #[cfg(feature = "map-shadow")]
    fn set_whirlwind_owner(&mut self, _owner: Option<whirlwind::Assignment>) {}
    #[cfg(feature = "map-shadow")]
    fn fitted_whirlwind(&self) -> Option<whirlwind::Resident> { None }
    #[cfg(feature = "map-shadow")]
    fn whirlwind_receipt(&mut self, _receipt: whirlwind::PoseReceipt) {}
    #[cfg(feature = "map-shadow")]
    fn player_cast_with_owner(&mut self, cast: PlayerCast, fcr: Option<u32>, held: bool,
        war_cry: Option<LocalWarCryOwner>, _spin: Option<(whirlwind::Write, whirlwind::Resident)>,
    ) -> Result<(), String> {
        self.player_cast_with_fcr(cast, fcr, held, war_cry)
    }

    fn set_local_war_cry_owner(&mut self, _owner: Option<LocalWarCryOwner>) {}

    fn player_cast(&mut self, cast: PlayerCast) -> Result<(), String> {
        Err(format!("skill {}: this world host draws no player", cast.skill))
    }
    /// An item-effect cast: its caster and target overlays and its missiles, without a cast clip. Default: nothing.
    fn item_cast(&mut self, _cast: crate::world_frame::ItemCast) -> Result<(), String> {
        Ok(())
    }
    /// The player's avatar still plays a cast clip (the original client takes no new cast click
    /// until its cast mode ends). Default: false.
    fn player_busy(&self) -> bool {
        false
    }
    /// Timing only. The spawn era and resident confirmed avatar on this exact leased scene frame.
    fn entry_frame(&self, _frame: u64, _confirmed: Option<LocalHero>) -> (u64, bool) {
        (0, false)
    }
    /// The host draws the local player's avatar (its load finished). Default: false.
    fn player_ready(&self) -> bool {
        false
    }
    /// A player-walkable route in act
    /// subtiles from `from` toward `to` over the plan's collision, a point every few subtiles, ending at the reached
    /// cell nearest `to` (`world_host::walk_route`). Default: None.
    fn walk_route(&self, _from: [u16; 2], _to: [u16; 2]) -> Option<Vec<[u16; 2]>> {
        None
    }
    /// loadperf dynfix (test driver roof tour): (targetId, act subtile centre, focus INSIDE now) of the loaded roof fade INSIDE
    /// boxes ([`crate::map_environment::MapEnvironment::target_box_centers`]). Default: none.
    fn roof_boxes(&self) -> Vec<(String, [u16; 2], bool)> {
        Vec::new()
    }
    /// What a human click from the player's act sub-tile `from`
    /// on `click` sends (`d2r_game::click_path`): Some(Some(end)) the local path's end, Some(None) no send (the
    /// path found nothing), None the cursor point as before (no grid, the start blocked here, or the switch off).
    /// Default: None.
    fn click_end(&self, _from: [u16; 2], _click: [u16; 2]) -> Option<Option<[u16; 2]>> {
        None
    }
    /// The plan collision of `click_route` and its act sub-tile origin,
    /// shared (one copy) so the connected client's movement lane draws the server's route
    /// (`d2r_game::click_path::WalkPlanner`). None before the grid is loaded. Default: None.
    fn walk_planner(&self) -> Option<d2r_game::click_path::WalkPlanner> {
        None
    }
    /// The connected client's plan collision with the server's objects stamped
    /// (same origin and size as `walk_planner`); the click path plans on it. None: the plan grid. Default: no-op.
    fn set_walk_objects(&self, _stamped: Option<d2r_game::click_path::WalkPlanner>) {}
    /// The act sub-tile under the cursor `pixel` on the horizontal plane at the
    /// floor height of the act sub-tile `at` (the hero), without a look at the terrain under the cursor or at the
    /// collision. For a held walk on a frame whose terrain is not resident yet and for a cursor off the terrain;
    /// the click path treats a closed or unknown sub-tile as a blocked target. Default: None.
    fn walk_plane_target(&self, _pixel: [f32; 2], _extent: [u32; 2], _at: [u16; 2]) -> Option<[u16; 2]> {
        None
    }
    /// The same click decision with optional planner completion. Outer None allows the cursor fallback,
    /// Some(None) refuses the click. Endpoint-only hosts carry no completion evidence.
    fn click_route(&self, from: [u16; 2], click: [u16; 2]) -> Option<Option<ClickEndpoint>> {
        Some(self.click_end(from, click)?.map(|end| ClickEndpoint { end, reached: None, detour: false }))
    }
    /// Complete connected-player Armageddon and Hurricane membership, including an empty frame.
    fn set_druid_states(&mut self, _states: Vec<DruidState>) {}
    /// The server ended the local player's state of skill `skill` (0xA9 off or a 0xAA list
    /// without it, d2r-client `state_fx`). The host ends that skill's running state overlay and tickers as a recast
    /// ends them. A console line, None when nothing of it ran. Default: None.
    fn player_state_end(&mut self, skill: u32) -> Option<String> {
        let _ = skill;
        None
    }
    /// Every client frame, the held cast of the local player: a repeat skill (skills.txt
    /// `repeat` = 1, Inferno 41) whose button is still down after its press and whose held commands (0x0F / 0x10) the
    /// client sends, aimed at `aim_xz` (HD ground of the last sent target); None when no such button is held. The host
    /// keeps the running channel of that cast going while it is Some (the viewer's held channel,
    /// `castapi::set_cast_held` and `inferno::set_cast_aim`). Default: ignored.
    fn player_held(&mut self, held: Option<PlayerHeld>) {
        let _ = held;
    }
    /// One server fact about a hydra unit (monstats hydra1..3, the pets of Hydra 62): its
    /// `0xAC`, an attack (`0x4C` / `0x4D`) or its end (DEATH / `0x0A`), positions in act HD as every server
    /// position. The host binds the unit to a head of the local cast and fires its bolts from the server's attacks
    /// (`hydra::server`). A console line, None when there is nothing to say. Default: None.
    fn hydra(&mut self, event: HydraEvent) -> Option<String> {
        let _ = event;
        None
    }
    /// A server skill event of the local player (`0xA3`): one Thunder Storm 57 strike, at its
    /// target, in act HD. The host draws it with the running Thunder Storm (`castapi::storm_server`). A console
    /// line when it is not drawn. Default: None.
    fn skill_event(&mut self, event: SkillEvent) -> Option<String> {
        let _ = event;
        None
    }
    /// The client's Bestiary render view (d2r-client `bestiary3d`, the d2r-es viewer's
    /// `bestiary_view` unchanged) draws with this host's scene, as in the viewer: its device and queue, environment,
    /// Standard pipeline, bound windows, lights, display chain and casters (shared, nothing loaded twice), and the
    /// camera rig's focus (where the preview unit takes its light). Default: None, the view is not drawn.
    #[cfg(feature = "map-viewer")]
    fn bestiary_scene(&mut self) -> Option<(&mut crate::world_host::scene::Scene, [f32; 3])> {
        None
    }
    fn memory_pressed(&self, _prev: bool) -> bool {
        false
    }
}

/// A world frame host with server objects, as one trait object: what the client's `open_host` returns
/// (`Box<dyn ObjectWorldHost>`; it upcasts to `dyn WorldFrameHost`). Every type with both traits has it.
#[cfg(feature = "map-shadow")]
pub trait ObjectWorldHost: crate::world_frame::WorldFrameHost + crate::object_pick::actors::ServerObjectHost {}
#[cfg(feature = "map-shadow")]
impl<T: crate::world_frame::WorldFrameHost + crate::object_pick::actors::ServerObjectHost + ?Sized> ObjectWorldHost for T {}

/// A world frame host with server objects and ground items, as one trait object: what the client's `open_host`
/// returns (`Box<dyn GroundWorldHost>`; it upcasts to `dyn ObjectWorldHost`). Every type with all three has it.
#[cfg(feature = "map-viewer")]
pub trait GroundWorldHost: crate::object_pick::actors::ObjectWorldHost + crate::ground_actors::GroundItemHost {}
#[cfg(feature = "map-viewer")]
impl<T: crate::object_pick::actors::ObjectWorldHost + crate::ground_actors::GroundItemHost + ?Sized> GroundWorldHost for T {}
