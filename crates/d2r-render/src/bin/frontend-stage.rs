//! realm batch: the 3D stages of the realm screens, headless, one launch.
//!
//! Reads the installed `charactercreatepanelhd` and `mainmenupanelhd` layouts (`d2r-ui` `frontend::stage3d`),
//! resolves every hero (`frontend_hero`), opens one `FrontendScene` with the character create stage and the
//! five character select acts, and dumps the presented output at 1920x1080:
//! - `create.png`: the seven create heroes (CharSel_Unselected, their armor parts and held items);
//! - `select-<class>.png`: each class alone in its act (FrontendNeutral), act = class % 5 + 1.
//!
//! The select heroes go through the realm path: statstring components decoded by `frontend_hero::gfx`
//! (parts, held items, weapon family). The components are a FIXTURE: each class's charstats.txt starting loadout,
//! encoded by the same D2MOO rule (`Items::starting_components`); a fresh realm character has only 0xFF.
//!
//!     frontend-stage --root <installed root> --out <dir> [--settle-ms 3000] [--skip-create | --skip-select] [--prepare]
//!
//! Output also `<out>/index.json`. Exit 0 when every frame was presented with its heroes drawn, 2 otherwise.
//! `--characters FILE` replaces that fixture with live realm characters: the rows `d2r-realm chars` writes from the
//! MCP character list (name, class, statstring appearance components); each character stands in its class's act
//! and gets the shot `select-<name>`. A row may also list `worn` items (`[code, head|tors|rarm|larm]`, from the save
//! that was imported): when its live summary is all 0xFF (the realm stores the imported `.d2s` header, which a tool
//! wrote without the appearance block), the components are encoded from those items by the save rule
//! (`Items::worn_components`), printed as a FIXTURE.
//! `--create-selected CLASS[,CLASS...]` adds a create shot `create-<class>` per class in which that hero is chosen:
//! it plays `CharSel_ToSelected` once, then loops `CharSel_Selected` (the settle time runs from residency). The
//! plain `create` shot is then left out (one GPU hold stays under 60 s).
//! `--prepare` opens no device: it builds the stages and loads every hero and held item on the CPU (game file mirror
//! and file cache warm), so it runs before the GPU hold. `--skip-create` / `--skip-select` split the batch in two
//! launches (each GPU hold under 60 s).
//! `--isolate CASE[,CASE...]`: after the first select shot, one more frame per case (`<shot>-iso-<case>.png`), each
//! case `asis` (the stage default, mode 2) or words joined by `+` from `fog1`, `fog2`, `nobloom`, `noatmo`, `noclouds`, `nofx`, `noibl` (`frontend::isolate`, diagnosis only).
//! `--lobby`: the lobby capture stage too (`specs::stage_specs_lobby`). Each `lobby-<who>` shot writes the
//! full view-0 frame (`<shot>.png`), the capture at the MainFigurine size (390 x 440 at 1080p) with its alpha
//! (`<shot>-capture.png`, straight alpha) and that capture drawn over a mid-grey 1920x1080 stand-in at the
//! MainFigurine rect (`<shot>-over.png`, the client's draw path). Then the figurines: each member view (1..8) takes
//! its loader's default class with that class's starting loadout (FIXTURE; view 8 repeats view 1's look, two actors
//! over one shared set), loaded after the open. The batch compares immediate and paced captures over a grey
//! stand-in, then checks resize and replacement at the same layout rects.

#[cfg(all(windows, feature = "map-viewer"))]
fn main() {
    let code = std::thread::Builder::new()
        .name("frontend-stage".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(imp::run)
        .map_err(|e| format!("spawn main thread: {e}"))
        .and_then(|h| h.join().map_err(|_| "main thread panicked".to_string()))
        .and_then(|r| r);
    std::process::exit(match code {
        Ok(code) => code,
        Err(e) => {
            eprintln!("frontend-stage: {e}");
            1
        }
    })
}

#[cfg(not(all(windows, feature = "map-viewer")))]
fn main() {
    eprintln!("frontend-stage needs Windows and the map-viewer feature");
    std::process::exit(1);
}

#[cfg(all(windows, feature = "map-viewer"))]
mod imp {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_render::world_host::frontend::{FrontendScene, LobbyCapture, LobbyFrame};
    use d2r_render::world_host::frontend::specs::{LiveColored as Live, stage_specs_lobby_colored};
    use d2r_ui::frontend::stage3d::CLASSES;

    struct Args {
        root: PathBuf,
        out: PathBuf,
        settle: Duration,
        /// `--skip-create`: the character select acts only.
        skip_create: bool,
        /// `--skip-select`: the character create stage only.
        skip_select: bool,
        /// `--prepare`: the CPU loads only, no device.
        prepare: bool,
        /// `--characters FILE`: live realm characters (`d2r-realm chars`).
        characters: Option<PathBuf>,
        /// `--create-selected`: create shots with this class chosen.
        create_selected: Vec<String>,
        /// `--ui`: each select shot also as `<shot>-ui.png`, the character select screen over the stage (GPU).
        ui: bool,
        /// `--fx-off`: each select shot also once per live particle program with that program's instances moved out
        /// (`<shot>-no-<program>.png`, diagnostics).
        fx_off: bool,
        /// `--fx-off-only a,b`: `--fx-off` for the programs whose path contains one of these, plus one frame with all of
        /// them out together (`<shot>-no-listed.png`).
        fx_only: Vec<String>,
        /// `--isolate`: the sky and tower isolation cases (`isolate`).
        isolate: Vec<String>,
        /// `--lobby`: the lobby capture stage and its shots.
        lobby: bool,
    }

    fn args() -> Result<Args, String> {
        let mut a = Args { root: PathBuf::from("."), out: PathBuf::from("frontend-stage"), settle: Duration::from_millis(3000), skip_create: false,
            skip_select: false, prepare: false, characters: None, create_selected: vec![], ui: false, fx_off: false, fx_only: vec![], isolate: vec![], lobby: false };
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            let mut v = || it.next().ok_or(format!("{k} needs a value"));
            match k.as_str() {
                "--skip-create" => a.skip_create = true,
                "--skip-select" => a.skip_select = true,
                "--prepare" => a.prepare = true,
                "--ui" => a.ui = true,
                "--fx-off" => a.fx_off = true,
                "--lobby" => a.lobby = true,
                _ => {}
            }
            if matches!(k.as_str(), "--skip-create" | "--skip-select" | "--prepare" | "--ui" | "--fx-off" | "--lobby") {
                continue;
            }
            match k.as_str() {
                "--root" => a.root = v()?.into(),
                "--out" => a.out = v()?.into(),
                "--characters" => a.characters = Some(v()?.into()),
                "--fx-off-only" => {
                    a.fx_off = true;
                    a.fx_only = v()?.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                }
                "--create-selected" => a.create_selected = v()?.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                "--isolate" => a.isolate = v()?.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                "--settle-ms" => a.settle = Duration::from_millis(v()?.parse().map_err(|e| format!("--settle-ms: {e}"))?),
                _ => return Err(format!("unknown option {k}")),
            }
        }
        if a.skip_create && a.skip_select && !a.lobby {
            return Err("--skip-create and --skip-select leave no stage".into());
        }
        Ok(a)
    }

    type Readback = (wgpu::Buffer, u32, u32, u32, wgpu::TextureFormat);

    #[derive(Default)]
    struct Grab {
        want: bool,
        pending: Option<Readback>,
        error: Option<String>,
        /// `--ui`: the stage output also goes into `target` by the client's present route (`FramePresenter`, the swap
        /// image of the realm window), for the UI pass after the frame.
        compose: bool,
        present: d2r_render::display_capture::FramePresenter,
        target: Option<wgpu::Texture>,
        route: Option<String>,
    }

    /// The realm window's swap format (`d2r-client` `realm_ui` `Gfx::new`: Rgba8Unorm, else Bgra8Unorm).
    const UI_TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    fn readback(device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) -> Readback {
        let (w, h) = (texture.width(), texture.height());
        let row = (w * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frontend-stage readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        (buffer, w, h, row, texture.format())
    }

    /// The client-casts read-back.
    fn present_into(grab: Rc<RefCell<Grab>>) -> impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) {
        move |device, _queue, encoder, texture| {
            let mut g = grab.borrow_mut();
            if !g.want {
                return;
            }
            g.want = false;
            if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
                g.error = Some(format!("output texture has no COPY_SRC ({:?})", texture.usage()));
                return;
            }
            g.pending = Some(readback(device, encoder, texture));
            if g.compose {
                let size = texture.size();
                if g.target.as_ref().is_none_or(|t| t.size() != size) {
                    g.target = Some(device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("frontend-stage realm window swap stand-in"),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: UI_TARGET,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                        texture_binding_view_dimension: None,
                        view_formats: &[],
                    }));
                }
                let Grab { present, target, route, .. } = &mut *g;
                *route = present.present(device, _queue, encoder, texture, target.as_ref().expect("target set above")).map(|r| format!("{:?} -> {UI_TARGET:?}: {r:?}", texture.format()));
            }
        }
    }

    fn save(grab: &RefCell<Grab>, device: &wgpu::Device, path: &Path) -> Result<(), String> {
        let pending = {
            let mut g = grab.borrow_mut();
            if let Some(e) = g.error.take() {
                return Err(e);
            }
            g.pending.take().ok_or("no frame was presented")?
        };
        write_png(pending, device, path)
    }

    fn write_png(r: Readback, device: &wgpu::Device, path: &Path) -> Result<(), String> {
        write_png_alpha(r, device, path, false)
    }

    /// `alpha`: RGBA with straight alpha from a premultiplied texture.
    fn write_png_alpha((buffer, w, h, row, format): Readback, device: &wgpu::Device, path: &Path, alpha: bool) -> Result<(), String> {
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let _ = device.poll(wgpu::PollType::Poll);
            match rx.try_recv() {
                Ok(r) => {
                    r.map_err(|e| e.to_string())?;
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
                Err(e) => return Err(format!("readback map: {e:?}")),
            }
        }
        let data = slice.get_mapped_range().map_err(|e| format!("read-back range: {e:?}"))?;
        let mut rgb = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let line = &data[(y * row) as usize..][..(w * 4) as usize];
            for p in line.chunks_exact(4) {
                match format {
                    wgpu::TextureFormat::Rgba8Unorm if alpha => {
                        let un = |c: u8| if p[3] == 0 { 0 } else { (u32::from(c) * 255 / u32::from(p[3])).min(255) as u8 };
                        rgb.extend([un(p[0]), un(p[1]), un(p[2]), p[3]]);
                    }
                    f if alpha => return Err(format!("capture format {f:?} not supported by the dump")),
                    wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => rgb.extend([p[0], p[1], p[2]]),
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => rgb.extend([p[2], p[1], p[0]]),
                    wgpu::TextureFormat::Rgb10a2Unorm => {
                        let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                        rgb.extend([(v & 1023) >> 2, ((v >> 10) & 1023) >> 2, ((v >> 20) & 1023) >> 2].map(|c| c as u8));
                    }
                    f => return Err(format!("output format {f:?} not supported by the dump")),
                }
            }
        }
        drop(data);
        buffer.unmap();
        if alpha {
            let covered = rgb.chunks_exact(4).filter(|pixel| pixel[3] != 0).count();
            if covered == 0 || covered == rgb.len() / 4 {
                return Err(format!("{}: expected a portrait surrounded by transparency, {covered} covered pixels", path.display()));
            }
        }
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(if alpha { png::ColorType::Rgba } else { png::ColorType::Rgb });
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).map_err(|e| e.to_string())
    }

    fn live_characters(path: &Path) -> Result<Vec<Live>, String> {
        let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut out = vec![];
        for c in doc["characters"].as_array().ok_or("characters: no list")? {
            let (Some(name), Some(class), Some(hex)) = (c["name"].as_str(), c["class"].as_str(), c["appearance"].as_str()) else {
                println!("FRONTEND live character skipped (no summary): {c}");
                continue;
            };
            if hex.len() != 22 {
                return Err(format!("{name}: appearance {hex:?} is not 11 bytes"));
            }
            let mut a = [0u8; 11];
            for (i, b) in a.iter_mut().enumerate() {
                *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|e| format!("{name}: {e}"))?;
            }
            let mut colors = [0xFFu8; 11];
            if let Some(chex) = c["colors"].as_str() {
                if chex.len() != 22 {
                    return Err(format!("{name}: colors {chex:?} is not 11 bytes"));
                }
                for (i, b) in colors.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&chex[2 * i..2 * i + 2], 16).map_err(|e| format!("{name} colors: {e}"))?;
                }
            }
            if !CLASSES.contains(&class) {
                return Err(format!("{name}: class {class:?}"));
            }
            let worn = c["worn"].as_array().map_or(vec![], |w| w.iter().filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string()))).collect());
            // the statstring act byte (`d2r-realm chars` writes it; 0 when absent)
            let act = c["act"].as_u64().map_or(0, |v| v as u8);
            out.push((name.to_string(), class.to_string(), a, colors, worn, act));
        }
        Ok(out)
    }

    /// Per-shot cap: residency plus settle normally takes a few seconds.
    const DEADLINE: Duration = Duration::from_secs(30);

    /// The gpu_run stop interface (`D2R_STOP_FILE`).
    fn stop_requested() -> bool {
        std::env::var_os("D2R_STOP_FILE").is_some_and(|p| Path::new(&p).exists())
    }

    /// `--ui`: the realm window's character select screen (`d2r-client` `realm_ui`: the installed layouts, the
    /// shared overlay without a settings store, the small font) drawn by the client's UI renderer over the stage frame
    /// in the swap stand-in. The rows are the `--characters` rows (name, class, level; expansion from the statstring
    /// flags 0x20); without them each class's row (FIXTURE).
    struct Ui {
        overlay: d2r_ui::overlay::Overlay,
        layouts: d2r_ui::frontend::Layouts,
        rows: Vec<d2r_ui::frontend::CharacterRow>,
        renderer: Option<d2r_ui::gpu::Renderer>,
    }

    impl Ui {
        fn open(characters: Option<&Path>) -> Result<Self, String> {
            let mut overlay = d2r_ui::overlay::Overlay::new(Box::new(d2r_ui::assets::GameReader::new()?), None)?;
            overlay.assets.set_large_font(false);
            overlay.options.restrict_to_npc_speech();
            let layouts = d2r_ui::frontend::Layouts::load(&overlay.assets)?;
            let row = |name: &str, class: &str, level: u8, expansion: bool| d2r_ui::frontend::CharacterRow {
                name: name.to_string(),
                class: CLASSES.iter().position(|c| *c == class).unwrap_or(0) as u8,
                level,
                expansion,
                ..Default::default()
            };
            let rows = match characters {
                Some(path) => {
                    let doc: serde_json::Value = serde_json::from_slice(&std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    doc["characters"].as_array().ok_or("characters: no list")?.iter().filter_map(|c| {
                        let flags = c["flags"].as_u64().unwrap_or(0);
                        Some(row(c["name"].as_str()?, c["class"].as_str()?, c["level"].as_u64().unwrap_or(1).min(99) as u8, flags & 0x20 != 0))
                    }).collect()
                }
                None => CLASSES.iter().take(7).map(|c| row(c, c, 1, true)).collect(),
            };
            Ok(Self { overlay, layouts, rows, renderer: None })
        }

        /// The last frame's stage output (in the swap stand-in) with the select screen over it, `who` selected.
        fn compose(&mut self, host: &FrontendScene, grab: &RefCell<Grab>, who: &str, path: &Path) -> Result<String, String> {
            let (target, route) = {
                let g = grab.borrow();
                (g.target.clone().ok_or("no swap stand-in")?, g.route.clone().ok_or("no present route from the stage output to the swap format")?)
            };
            let (_, device, queue) = host.gpu();
            let (w, h) = (target.width(), target.height());
            let mut select = d2r_ui::frontend::character_select::CharacterSelect::default();
            select.selected = self.rows.iter().position(|r| r.name.eq_ignore_ascii_case(who) || CLASSES.get(r.class as usize).is_some_and(|c| c.eq_ignore_ascii_case(who)));
            let input = d2r_ui::ui::Input { cursor: [-1., -1.], dt: 1. / 60., ..Default::default() };
            let (rows, layouts) = (&self.rows, &self.layouts);
            // two frames: scroll offsets and list layouts settle from the previous frame (`realm_ui` `Check::shot`)
            let _ = self.overlay.custom(&input, w, h, |ui| {
                select.draw(ui, layouts, rows, false, &[]);
            });
            let out = self.overlay.custom(&input, w, h, |ui| {
                select.draw(ui, layouts, rows, false, &[]);
            });
            let renderer = self.renderer.get_or_insert_with(|| d2r_ui::gpu::Renderer::new(device, queue, UI_TARGET));
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frontend-stage realm UI") });
            renderer.encode(device, queue, &mut encoder, &view, &out.list, self.overlay.glyphs(), w, h);
            let pending = readback(device, &mut encoder, &target);
            queue.submit([encoder.finish()]);
            write_png(pending, device, path)?;
            Ok(route)
        }
    }

    /// MainFigurine (780 x 880 layout units of the 2160-high layout) at 1080p.
    const MAIN_FIGURINE: [u32; 2] = [390, 440];

    /// The lobby shot's capture files: the capture with alpha, and the capture drawn over a grey stand-in at the
    /// MainFigurine rect (x -390 from the centre, y 384, in layout units; halved for 1080p).
    fn lobby_files(host: &mut FrontendScene, out: &Path, name: &str) -> Result<Vec<String>, String> {
        let (device, queue) = {
            let (_, d, q) = host.gpu();
            (d.clone(), q.clone())
        };
        let (device, queue) = (&device, &queue);
        let capture = host.capture_texture(0).ok_or("no capture")?.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frontend-stage lobby capture") });
        let pending = readback(device, &mut encoder, &capture);
        queue.submit([encoder.finish()]);
        let file = format!("{name}-capture.png");
        write_png_alpha(pending, device, &out.join(&file), true)?;
        let stand_in = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frontend-stage lobby stand-in"),
            size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: UI_TARGET,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let view = stand_in.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frontend-stage lobby over") });
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frontend-stage lobby stand-in clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 1. }), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        let drawn = host.draw_capture(&mut encoder, &view, UI_TARGET, [1920, 1080], 0, [960. - 195., 192., 390., 440.])?;
        if !drawn {
            return Err("the capture was not drawn".into());
        }
        let pending = readback(device, &mut encoder, &stand_in);
        queue.submit([encoder.finish()]);
        let over = format!("{name}-over.png");
        write_png(pending, device, &out.join(&over))?;
        Ok(vec![file, over])
    }

    /// A lobby view's rect at 1080p (layout units of the 2160-high layout halved, x from the centre): the
    /// MainFigurine (-390, 384, 780 x 880) and Figurine n (-1562 + 380 (n - 1), 1634, 466 x 525).
    fn lobby_rect(view: u32) -> [f32; 4] {
        if view == 0 {
            [960. - 195., 192., 390., 440.]
        } else {
            [960. + (-1562. + 380. * (view - 1) as f32) / 2., 817., 233., 262.5]
        }
    }

    fn lobby_target(device: &wgpu::Device, [width, height]: [u32; 2]) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frontend-stage figurines stand-in"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: UI_TARGET,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    }

    fn clear_lobby(device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::Texture) {
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("frontend-stage figurines stand-in clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 1. }), store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        }));
        queue.submit([encoder.finish()]);
    }

    fn paced_lobby_frame(host: &mut FrontendScene, placements: &[LobbyCapture], target: &wgpu::Texture) -> Result<LobbyFrame, String> {
        let (_, device, queue) = host.gpu();
        clear_lobby(device, queue, target);
        let frame = host.lobby_capture(placements, target)?;
        if let Some(err) = frame.capture_error {
            return Err(err);
        }
        Ok(frame)
    }

    fn profile_lobby(host: &mut FrontendScene, placements: &[LobbyCapture], target: &wgpu::Texture) -> Result<(), String> {
        let mut samples = vec![];
        let mut refreshes = [0; 9];
        let mut reused = 0;
        for i in 0..48 {
            if stop_requested() {
                return Err("lobby profile stopped".into());
            }
            let start = Instant::now();
            let frame = paced_lobby_frame(host, placements, target)?;
            if i >= 16 {
                if frame.drawn != placements.len() {
                    return Err(format!("lobby profile: drew {} of {} views after warm-up", frame.drawn, placements.len()));
                }
                samples.push(start.elapsed().as_secs_f64() * 1e3);
                if let Some(view) = frame.refreshed {
                    refreshes[view as usize] += 1;
                } else {
                    reused += 1;
                }
            }
            std::thread::sleep(Duration::from_millis(16).saturating_sub(start.elapsed()));
        }
        samples.sort_by(f64::total_cmp);
        if placements.iter().any(|p| refreshes[p.view as usize] == 0) {
            return Err(format!("a lobby view missed its refresh opportunity: {refreshes:?}"));
        }
        println!("FRONTEND paced lobby {} views: CPU median {:.2} ms max {:.2} ms, refreshes {refreshes:?}, reused {reused}/{} redraws",
            placements.len(), (samples[15] + samples[16]) / 2., samples[31], samples.len());
        Ok(())
    }

    fn dump_lobby(device: &wgpu::Device, queue: &wgpu::Queue, target: &wgpu::Texture, out: &Path, name: &str) -> Result<(), String> {
        let mut encoder = device.create_command_encoder(&Default::default());
        let pending = readback(device, &mut encoder, target);
        queue.submit([encoder.finish()]);
        write_png(pending, device, &out.join(name))
    }

    /// Compare the submitted view matrix with the installed camera offset, using the main eye as origin.
    fn check_capture_camera(view: u32, matrix: &[f32; 16], offset: [f32; 3], main: &mut Option<glam::Vec3>) -> Result<(), String> {
        use glam::{Mat4, Vec3};
        let eye = Mat4::from_cols_array(matrix).inverse().transform_point3(Vec3::ZERO);
        if view == 0 { *main = Some(eye); }
        let expected = main.ok_or("missing main capture camera")? + Vec3::from_array(offset) * view as f32;
        if !eye.is_finite() || !eye.abs_diff_eq(expected, 0.01) {
            return Err(format!("view {view}: submitted eye {eye:?}, expected {expected:?}"));
        }
        println!("FRONTEND capture view {view}: eye {eye:?}, expected {expected:?}");
        Ok(())
    }

    fn profile_immediate(host: &mut FrontendScene, lobby: usize, placements: &[LobbyCapture],
        offset: [f32; 3], target: &wgpu::Texture) -> Result<(), String> {
        let (_, device, queue) = host.gpu();
        let (device, queue) = (device.clone(), queue.clone());
        let target_view = target.create_view(&Default::default());
        let extent = [target.width(), target.height()];
        let mut samples = Vec::new();
        let mut main = None;
        for i in 0..48 {
            if stop_requested() { return Err("immediate Lobby profile stopped".into()); }
            let start = Instant::now();
            clear_lobby(&device, &queue, target);
            for &LobbyCapture { view, slot, rect } in placements {
                host.select(lobby, Some(slot))?;
                host.choose(None);
                let size = [rect[2].round() as u32, rect[3].round() as u32];
                let frame = host.capture(view, size, &mut |_, _, _, _| {})?;
                if !frame.presented || frame.drawn[0] != 1 {
                    return Err(format!("view {view}: presented {}, bodies {}", frame.presented, frame.drawn[0]));
                }
                if i == 0 { check_capture_camera(view, &frame.view_matrix, offset, &mut main)?; }
                let mut encoder = device.create_command_encoder(&Default::default());
                if !host.draw_capture(&mut encoder, &target_view, target.format(), extent, view, rect)? {
                    return Err(format!("view {view}: missing immediate capture"));
                }
                queue.submit([encoder.finish()]);
            }
            if i >= 16 { samples.push(start.elapsed().as_secs_f64() * 1e3); }
            std::thread::sleep(Duration::from_millis(16).saturating_sub(start.elapsed()));
        }
        samples.sort_by(f64::total_cmp);
        println!("FRONTEND immediate lobby {} views: CPU median {:.2} ms max {:.2} ms, {} refreshes per requested view",
            placements.len(), (samples[15] + samples[16]) / 2., samples[31], samples.len());
        Ok(())
    }

    /// The figurines check (module docs): returns the files written.
    fn figurines(host: &mut FrontendScene, root: &Path, out: &Path, stages: &[d2r_render::world_host::frontend::StageSpec]) -> Result<Vec<String>, String> {
        use d2r_render::frontend_hero::gfx::Items;
        let lobby = host.capture_stage().ok_or("no capture stage")?;
        let mut source = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
        let items = Items::load(&mut source)?;
        let mut wants = vec![];
        for l in host.capture_loaders() {
            let class = CLASSES[usize::from(l.class.ok_or_else(|| format!("view {} has no class", l.view))?)];
            wants.push((l.view, class, items.starting_components(class)?));
        }
        if !wants.iter().map(|w| w.0).eq(1..=8) {
            return Err(format!("expected installed member view indices 1 through 8, got {wants:?}"));
        }
        if stages[lobby].heroes.is_empty() { return Err("fixture needs a main Lobby hero".into()); }
        let offset = stages[lobby].capture_offset.ok_or("missing installed Lobby camera offset")?;
        if offset == [0.; 3] { return Err("nine-view camera control needs distinct installed camera positions".into()); }
        if let Some(&(_, c, g)) = wants.first()
            && let Some(last) = wants.last_mut()
        {
            (last.1, last.2) = (c, g);
        }
        let t = Instant::now();
        let mut slots = std::collections::BTreeMap::new();
        while slots.len() < wants.len() {
            for (view, class, gfx) in &wants {
                if let Some(s) = host.lobby_member(*view, Some((class, *gfx)))? {
                    slots.insert(*view, s);
                }
            }
            if t.elapsed() > Duration::from_secs(20) || stop_requested() {
                return Err(format!("{} of {} member looks loaded in {:.1} s", slots.len(), wants.len(), t.elapsed().as_secs_f32()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("FRONTEND lobby figurines: {} member looks loaded in {:.1} s, slots {slots:?}", slots.len(), t.elapsed().as_secs_f32());
        // the main portrait: the lobby stage's first hero
        slots.insert(0, 0);
        let (device, queue) = {
            let (_, d, q) = host.gpu();
            (d.clone(), q.clone())
        };
        let stand_in = lobby_target(&device, [1920, 1080]);
        clear_lobby(&device, &queue, &stand_in);
        let mut files = vec![];
        let mut placements: Vec<_> = slots.iter().map(|(&view, &slot)| LobbyCapture { view, slot, rect: lobby_rect(view) }).collect();
        let main = placements[0];
        let outside = LobbyCapture { view: 9, ..main };
        for (invalid, expected) in [(vec![main, main], "duplicate capture view 0"), (vec![outside], "no capture view 9")] {
            match host.lobby_capture(&invalid, &stand_in) {
                Err(error) if error.contains(expected) => {}
                Err(error) => return Err(format!("view control expected {expected:?}, got {error:?}")),
                Ok(_) => return Err(format!("view control accepted {expected:?}")),
            }
        }
        profile_immediate(host, lobby, &placements[..1], offset, &stand_in)?;
        profile_immediate(host, lobby, &placements, offset, &stand_in)?;
        for &v in slots.keys() {
            let capture = host.capture_texture(v).ok_or_else(|| format!("view {v}: no capture"))?.clone();
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frontend-stage figurine readback") });
            let pending = readback(&device, &mut encoder, &capture);
            queue.submit([encoder.finish()]);
            let file = format!("lobby-view{v}-capture.png");
            write_png_alpha(pending, &device, &out.join(&file), true)?;
            files.push(file);
        }
        let name = "lobby-figurines-over.png";
        dump_lobby(&device, &queue, &stand_in, out, name)?;
        files.push(name.into());

        profile_lobby(host, &placements[..1], &stand_in)?;
        profile_lobby(host, &placements, &stand_in)?;
        let name = "lobby-paced-over.png";
        dump_lobby(&device, &queue, &stand_in, out, name)?;
        files.push(name.into());

        for (extent, name) in [([2400, 1350], "lobby-paced-dpi150.png"), ([1440, 1080], "lobby-paced-narrow.png")] {
            let resized = lobby_target(&device, extent);
            let factor = extent[1] as f32 / 1080.;
            let scaled: Vec<_> = placements.iter().map(|p| {
                let [x, y, w, h] = p.rect;
                LobbyCapture { rect: [extent[0] as f32 / 2. + (x - 960.) * factor, y * factor, w * factor, h * factor], ..*p }
            }).collect();
            let f = paced_lobby_frame(host, &scaled, &resized)?;
            if f.drawn != scaled.len() {
                return Err(format!("resize {extent:?}: drew {} of {} existing views", f.drawn, scaled.len()));
            }
            profile_lobby(host, &scaled, &resized)?;
            for p in &scaled {
                let capture = host.capture_texture(p.view).ok_or("missing resized capture")?;
                let expected = [p.rect[2].round() as u32, p.rect[3].round() as u32];
                if [capture.width(), capture.height()] != expected {
                    return Err(format!("view {}: capture did not refresh at size {expected:?}", p.view));
                }
            }
            dump_lobby(&device, &queue, &resized, out, name)?;
            files.push(name.into());
        }

        let old = placements.pop().ok_or("no member to replace")?;
        host.lobby_member(old.view, None)?;
        let f = paced_lobby_frame(host, &placements, &stand_in)?;
        if f.drawn != placements.len() {
            return Err(format!("removal: expected {} views, drew {}", placements.len(), f.drawn));
        }
        let name = "lobby-paced-member-removed.png";
        dump_lobby(&device, &queue, &stand_in, out, name)?;
        files.push(name.into());
        let (_, class, gfx) = wants[1];
        let begin = Instant::now();
        let slot = loop {
            if let Some(slot) = host.lobby_member(old.view, Some((class, gfx)))? {
                break slot;
            }
            if begin.elapsed() > Duration::from_secs(3) || stop_requested() {
                return Err("lobby replacement did not load".into());
            }
            std::thread::sleep(Duration::from_millis(16));
        };
        if slot != old.slot {
            return Err("lobby replacement did not reuse its actor slot".into());
        }
        placements.push(LobbyCapture { slot, ..old });
        profile_lobby(host, &placements, &stand_in)?;
        let name = "lobby-paced-member-replaced.png";
        dump_lobby(&device, &queue, &stand_in, out, name)?;
        files.push(name.into());
        Ok(files)
    }

    pub fn run() -> Result<i32, String> {
        let a = args()?;
        std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
        let t0 = Instant::now();
        if d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?.is_none() {
            return Err("GameFiles inactive (D2R_GAME_FILES / D2R_CASCLIB)".into());
        }
        let live = a.characters.as_deref().map(live_characters).transpose()?;
        if let Some(l) = &live {
            println!("FRONTEND {} live realm characters", l.len());
        }
        let (stages, shots) = stage_specs_lobby_colored(&a.root, a.skip_create, a.skip_select, a.lobby, live.as_deref())?;
        // (shot, stage, shown hero, chosen create hero)
        let mut shots: Vec<(String, usize, Option<usize>, Option<usize>)> = shots.into_iter().map(|(n, s, h)| (n, s, h, None)).collect();
        if !a.skip_create && !a.create_selected.is_empty() {
            shots.retain(|s| s.0 != "create");
            for class in &a.create_selected {
                let i = stages[0].heroes.iter().position(|h| h.hero.class.name.eq_ignore_ascii_case(class))
                    .ok_or_else(|| format!("--create-selected: no create hero of class {class}"))?;
                shots.insert(shots.iter().filter(|s| s.3.is_some()).count(), (format!("create-{}", class.to_ascii_lowercase()), 0, None, Some(i)));
            }
        }
        println!("FRONTEND {} stages, {} shots, resolved {:.1} s", stages.len(), shots.len(), t0.elapsed().as_secs_f32());
        if a.prepare {
            let [s, looks, items] = FrontendScene::prepare(&a.root, &stages)?;
            println!("FRONTEND prepared on the CPU {:.1} s: {s} stages, {looks} hero looks, {items} item units", t0.elapsed().as_secs_f32());
            return Ok(0);
        }
        let mut host = FrontendScene::open(a.root.clone(), "dx12", [1920, 1080], &stages)?;
        println!("FRONTEND open {:.1} s: stages {:?}", t0.elapsed().as_secs_f32(), host.stage_names());
        let grab = Rc::new(RefCell::new(Grab { compose: a.ui, ..Grab::default() }));
        let mut present = present_into(grab.clone());
        let mut ui = if a.ui { Some(Ui::open(a.characters.as_deref())?) } else { None };
        let mut rows = vec![];
        let mut failed = 0;
        let mut frames = 0u64;
        for (name, stage, hero, chosen) in &shots {
            if stop_requested() {
                println!("FRONTEND STOP requested: {name} and later shots skipped");
                failed += 1;
                break;
            }
            host.select(*stage, *hero)?;
            host.choose(*chosen);
            let begin = Instant::now();
            let deadline = begin + DEADLINE;
            let mut resident_at = None;
            let mut last = None;
            // Residency, then the settle time (clip phase and environment blend) before the dump.
            loop {
                let r = host.frame(&mut present)?;
                frames += 1;
                if r.resident && host.tint_ready() && resident_at.is_none() {
                    resident_at = Some(Instant::now());
                }
                let settled = resident_at.is_some_and(|t| t.elapsed() >= a.settle);
                last = Some(r);
                if settled || Instant::now() > deadline || stop_requested() {
                    break;
                }
            }
            grab.borrow_mut().want = true;
            let lobby = stages[*stage].capture_offset.is_some();
            let r = if lobby { host.capture(0, MAIN_FIGURINE, &mut present)? } else { host.frame(&mut present)? };
            frames += 1;
            let path = a.out.join(format!("{name}.png"));
            let saved = save(&grab, host.device(), &path);
            if lobby {
                let c = lobby_files(&mut host, &a.out, name);
                println!("FRONTEND {name} capture: {}", c.as_ref().map_or_else(|e| format!("FAILED ({e})"), |f| f.join(", ")));
                if c.is_err() {
                    failed += 1;
                }
                rows.push(serde_json::json!({"shot": format!("{name}-capture"), "files": c.as_ref().ok(), "error": c.as_ref().err()}));
            }
            let composed = match ui.as_mut().filter(|_| name.starts_with("select-")) {
                Some(ui) => {
                    let file = format!("{name}-ui.png");
                    let r = ui.compose(&host, &grab, &name["select-".len()..], &a.out.join(&file));
                    println!("FRONTEND {name} UI over the stage: {}", r.as_ref().map_or_else(|e| format!("FAILED ({e})"), |route| format!("{file} (route {route})")));
                    if r.is_err() {
                        failed += 1;
                    }
                    Some(r.map(|_| file))
                }
                None => None,
            };
            let want = if hero.is_some() { 1 } else { stages[*stage].heroes.len() };
            let ok = saved.is_ok() && r.presented && r.resident && r.drawn[0] == want;
            if !ok {
                failed += 1;
            }
            println!("FRONTEND {name}: presented {} resident {} bodies {}/{want} items {} {:.1} s{}", r.presented, r.resident, r.drawn[0], r.drawn[1],
                begin.elapsed().as_secs_f32(), saved.as_ref().err().map_or(String::new(), |e| format!(" dump error: {e}")));
            println!("FRONTEND {name} {}: {}", if r.resident { "state" } else { "not resident" }, r.state);
            let _ = last;
            rows.push(serde_json::json!({"shot": name, "stage": stage, "hero": hero, "chosen": chosen, "presented": r.presented, "resident": r.resident,
                "bodies": r.drawn[0], "items": r.drawn[1], "expected_bodies": want, "file": saved.is_ok().then(|| format!("{name}.png")), "error": saved.err(),
                "ui_file": composed.as_ref().and_then(|c| c.as_ref().ok().cloned()), "ui_error": composed.and_then(|c| c.err())}));
            if !a.isolate.is_empty() && name.starts_with("select-") && !rows.iter().any(|r| r.get("case").is_some()) {
                use d2r_render::world_host::frontend::isolate::Case;
                for c in &a.isolate {
                    let case = Case::parse(c)?;
                    host.isolate(case)?;
                    for _ in 0..6 {
                        host.frame(&mut present)?;
                        frames += 1;
                    }
                    grab.borrow_mut().want = true;
                    host.frame(&mut present)?;
                    frames += 1;
                    let file = format!("{name}-iso-{}.png", c.replace('+', "-"));
                    let saved = save(&grab, host.device(), &a.out.join(&file));
                    println!("FRONTEND {name} isolation case {c} ({case:?}): {}", saved.as_ref().map_or_else(|e| format!("FAILED ({e})"), |_| file.clone()));
                    if saved.is_err() {
                        failed += 1;
                    }
                    rows.push(serde_json::json!({"shot": format!("{name}-iso-{c}"), "case": c, "file": saved.is_ok().then_some(file), "error": saved.err()}));
                }
                host.isolate(Case::default())?;
            }
            if a.fx_off && name.starts_with("select-") {
                let mut programs = host.programs();
                if !a.fx_only.is_empty() {
                    programs.retain(|(p, _)| a.fx_only.iter().any(|f| p.contains(f.as_str())));
                    if programs.len() > 1 {
                        let n: usize = programs.iter().map(|(_, c)| *c).sum();
                        programs.push((programs.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join("|"), n));
                    }
                }
                for (program, count) in programs {
                    let moved: usize = program.split('|').map(|p| host.stash_program(p)).sum();
                    for _ in 0..4 {
                        host.frame(&mut present)?;
                        frames += 1;
                    }
                    grab.borrow_mut().want = true;
                    host.frame(&mut present)?;
                    frames += 1;
                    let stem = if program.contains('|') { "listed".to_string() } else { Path::new(&program).file_stem().map_or("program".into(), |s| s.to_string_lossy().to_ascii_lowercase()) };
                    let file = format!("{name}-no-{stem}.png");
                    let saved = save(&grab, host.device(), &a.out.join(&file));
                    host.restore_programs();
                    println!("FRONTEND {name} without {program} ({moved} of {count} instances moved out): {}", saved.as_ref().map_or_else(|e| format!("FAILED ({e})"), |_| file.clone()));
                    rows.push(serde_json::json!({"shot": format!("{name}-no-{stem}"), "program": program, "moved": moved, "file": saved.is_ok().then_some(file), "error": saved.err()}));
                }
            }
        }
        if a.lobby && !stop_requested() {
            let f = figurines(&mut host, &a.root, &a.out, &stages);
            println!("FRONTEND lobby figurines: {}", f.as_ref().map_or_else(|e| format!("FAILED ({e})"), |f| f.join(", ")));
            if f.is_err() {
                failed += 1;
            }
            rows.push(serde_json::json!({"shot": "lobby-figurines", "files": f.as_ref().ok(), "error": f.as_ref().err()}));
        }
        let index = serde_json::json!({"extent": [1920, 1080], "settle_ms": a.settle.as_millis() as u64, "frames": frames,
            "seconds": t0.elapsed().as_secs_f32(), "shots": rows});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        host.close()?;
        println!("FRONTEND done {:.1} s, {} shots, {failed} failed, {frames} frames", t0.elapsed().as_secs_f32(), shots.len());
        Ok(if failed == 0 { 0 } else { 2 })
    }
}
