//! bummybend on desktop (Linux / Steam Deck, macOS, Windows): two windows, OUTPUT and CONTROLS.
// Windows release builds are a windowed app: no console window behind the two real ones. (Command-line flags
// still work when the output is redirected, which is how CI runs --selftest.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod audio;
mod codec;
mod midi_io;
mod shots;
mod source;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bummycore::app::App;
use bummycore::ui::Action;
use bummycore::wgpu;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use source::{Source, Wake};

struct Args {
    source: Option<String>,
    res: Option<String>,
    scene: Option<String>,
    fps: f32,
}

struct Win {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl Win {
    fn new(instance: &wgpu::Instance, window: Arc<Window>) -> Result<Self, String> {
        let surface = instance.create_surface(window.clone()).map_err(|e| e.to_string())?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Bgra8Unorm,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            color_space: Default::default(),
        };
        Ok(Win { window, surface, config })
    }
    fn configure(&mut self, device: &wgpu::Device, adapter: &wgpu::Adapter, vsync: bool) {
        let caps = self.surface.get_capabilities(adapter);
        let size = self.window.inner_size();
        self.config.format = caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]);
        self.config.width = size.width.max(1);
        self.config.height = size.height.max(1);
        self.config.present_mode = if vsync { wgpu::PresentMode::Fifo }
            else if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) { wgpu::PresentMode::Mailbox }
            else if caps.present_modes.contains(&wgpu::PresentMode::Immediate) { wgpu::PresentMode::Immediate }
            else { wgpu::PresentMode::Fifo };
        self.surface.configure(device, &self.config);
    }
    fn frame(&mut self, device: &wgpu::Device) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(device, &self.config);
                None
            }
            _ => None,
        }
    }
}

struct Running {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    out: Win,
    ui: Win,
    app: App,
    source: Option<Source>,
    source2: Option<Source>,
    seen: u64,
    seen2: u64,
    wake: Arc<Wake>,
    midi: midi_io::MidiIo,
    cursor: (f32, f32),
    finger: Option<u64>,
    frames: u64,
    auto_place: u32,
    last_scan: Instant,
    dialog: Option<std::sync::mpsc::Receiver<(String, Option<PathBuf>)>>,
    skipped_sec: u32,
    sec: Instant,
    last_stats: Instant,
    next_tick: Instant,
    audio_in: Option<audio::AudioIn>,
    audio_out: Option<audio::AudioOut>,
    /// the running H.264 stage's keyframe gap and its live knobs (the stage itself is handed to the app)
    h264: Option<(i64, std::sync::Arc<std::sync::Mutex<bummycore::mosh::Knobs>>)>,
    last_retry: Instant,
}

struct Shell {
    args: Args,
    run: Option<Running>,
}

/// Steam Deck: hold the GPU at full clock while bummybend runs (it idles at 200 MHz and takes seconds to
/// ramp up, which drops frames when heavy effects are switched on). Uses the optional helper described in
/// docs/steam-deck.md; without it this does nothing.
fn gpu_clock(level: &str) {
    const HELPER: &str = "/etc/bummybend/gpu-level";
    if cfg!(target_os = "linux") && std::path::Path::new(HELPER).exists() {
        let ok = std::process::Command::new("sudo").args(["-n", HELPER, level]).stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if ok && level == "high" {
            println!("GPU held at full clock while bummybend runs");
        }
    }
}

fn data_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").or(std::env::var_os("USERPROFILE")).unwrap_or_default());
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/bummybend")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or(home).join("bummybend")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or(home.join(".config")).join("bummybend")
    }
}

fn pictures_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").or(std::env::var_os("USERPROFILE")).unwrap_or_default());
    home.join("Pictures").join("bummybend")
}

impl Running {
    fn monitors(&self) -> Vec<winit::monitor::MonitorHandle> {
        self.out.window.available_monitors().collect()
    }

    fn refresh_lists(&mut self) {
        let m = &mut self.app.model;
        m.devices = source::capture_devices();
        m.files = source::media_files();
        m.audio_inputs = audio::sources();
        self.last_scan = Instant::now();
    }

    fn refresh_monitors(&mut self) {
        let mons = self.monitors();
        let m = &mut self.app.model;
        m.monitors = mons.iter().map(|h| {
            let s = h.size();
            let hz = h.refresh_rate_millihertz().map_or(String::new(), |r| format!(" @ {} Hz", (r as f32 / 1000.0).round()));
            format!("{}  {}x{}{hz}", h.name().unwrap_or("screen".into()), s.width, s.height)
        }).collect();
        // the device's own screen (a laptop-style eDP panel like the Steam Deck's)
        m.builtin_screen = mons.iter().position(|h| h.name().is_some_and(|n| {
            let n = n.to_uppercase();
            n.starts_with("EDP") || n.starts_with("LVDS") || n.starts_with("DSI") || n.contains("BUILT-IN")
        })).unwrap_or(0);
    }

    /// Put OUTPUT or CONTROLS fullscreen on a screen, or back in a window. The other window gets out of the way.
    fn place(&mut self, controls: bool, monitor: Option<usize>) {
        let mons = self.monitors();
        let monitor = monitor.filter(|_| !mons.is_empty()).map(|i| i.min(mons.len() - 1));
        let other = if controls { self.app.model.out_screen } else { self.app.model.ui_screen };
        if monitor.is_some() && other == monitor {
            self.place(!controls, None);
        }
        let win = if controls { &self.ui.window } else { &self.out.window };
        win.set_fullscreen(monitor.map(|i| Fullscreen::Borderless(Some(mons[i].clone()))));
        if controls { self.app.model.ui_screen = monitor } else { self.app.model.out_screen = monitor }
    }

    fn default_out_screen(&self) -> usize {
        let n = self.monitors().len();
        (0..n).find(|i| *i != self.app.model.builtin_screen).unwrap_or(0)
    }

    fn toggle_fullscreen(&mut self) {
        if self.app.model.out_screen.is_some() {
            self.place(false, None);
        } else {
            let want = self.app.wanted_out_screen.flatten().filter(|i| *i < self.monitors().len()).unwrap_or(self.default_out_screen());
            self.place(false, Some(want));
        }
    }

    fn open_source(&mut self, target: &str) {
        let (w, h, yuv) = self.app.frame_format();
        self.source = None; // stop the old ffmpeg first
        self.seen = 0;
        self.h264 = None;
        self.app.h264 = None;
        self.app.model.target = target.to_string();
        if !target.is_empty() {
            let s = Source::open(target, w, h, yuv, &self.app.model.capmode, Some(self.wake.clone()));
            self.app.model.stats.source = s.desc.clone();
            self.source = Some(s);
        }
    }

    fn open_source2(&mut self) {
        let (w, h, yuv) = self.app.frame_format();
        self.source2 = None;
        self.seen2 = 0;
        let t = self.app.model.src2.clone();
        if !t.is_empty() {
            self.source2 = Some(Source::open(&t, w, h, yuv, "", None));
        }
    }

    /// Start / stop the H.264 stage as its effects are switched on and off.
    fn update_stages(&mut self) {
        let p = &self.app.model.patch;
        let knobs = bummycore::mosh::Knobs::of(p);
        let on = bummycore::mosh::on(p);
        // the keyframe gap is fixed when an encoder starts, so restart it when that knob moves
        let gap = bummycore::mosh::gap(p.g("h264drop_x"));
        if self.h264.as_ref().is_some_and(|(g, _)| !on || *g != gap) {
            self.h264 = None;
            self.app.h264 = None;
        }
        match &self.h264 {
            Some((_, live)) => *live.lock().unwrap() = knobs,
            None if on => {
                let (w, h, yuv) = self.app.frame_format();
                if let Some(stage) = codec::CodecStage::start(w, h, yuv, gap, knobs) {
                    self.h264 = Some((gap, stage.knobs.clone()));
                    self.app.h264 = Some(Box::new(stage));
                }
            }
            None => {}
        }
    }

    /// Open sound in / out only while an effect needs it.
    fn update_audio(&mut self) {
        let p = &self.app.model.patch;
        let need_in = p.any_on(bummycore::meta::META.set("NEEDS_AUDIO"));
        if need_in && self.audio_in.as_ref().map_or(true, |a| a.device != self.app.model.audio_in) {
            self.audio_in = None;
            self.audio_in = audio::AudioIn::open(&self.app.model.audio_in, bummycore::meta::META.c.AUDIO_N);
        } else if !need_in {
            self.audio_in = None;
        }
        let loop_on = p.on("soundloop");
        if loop_on && self.audio_out.is_none() {
            self.audio_out = audio::AudioOut::open();
        } else if !loop_on {
            self.audio_out = None;
        }
        let smoothing = p.g("audmod_x") as f32;
        let feed = p.on("audmix") || p.on("soundloop") || p.on("addraudio");
        self.app.loudness = self.audio_in.as_ref().map(|a| a.loudness(smoothing));
        if let Some(a) = self.audio_in.as_ref().filter(|_| feed) {
            self.app.set_audio(&a.samples());
        }
        if let Some(out) = self.audio_out.as_ref().filter(|_| self.app.engine.loop_active) {
            out.write(&self.app.engine.read_grab());
        }
    }

    fn default_source(&self) -> String {
        // a capture card if there is one: on macOS / Windows skip built-in cameras and screen capture
        let m = &self.app.model;
        let not_cards = ["camera", "capture screen", "desk view", "facetime", "obs virtual"];
        if let Some(d) = m.devices.iter().find(|d| !not_cards.iter().any(|w| d.label.to_lowercase().contains(w))) {
            return d.target.clone();
        }
        m.files.first().or(m.devices.first()).map(|s| s.target.clone()).unwrap_or_default()
    }

    fn file_dialog(&mut self, kind: &str) {
        let (tx, rx) = std::sync::mpsc::channel();
        let kind = kind.to_string();
        let job = move || {
            let d = rfd::FileDialog::new();
            let path = match kind.as_str() {
                "export" => d.add_filter("bummybend bindings", &["json"]).set_file_name("bummybend-midi.json").save_file(),
                "import" => d.add_filter("bummybend bindings", &["json"]).pick_file(),
                _ => d.add_filter("Videos", &["mp4", "mkv", "mov", "webm", "avi", "m4v"]).pick_file(),
            };
            let _ = tx.send((kind, path));
        };
        if cfg!(target_os = "macos") { job() } else { std::thread::spawn(job); } // macOS dialogs must run on the main thread
        self.dialog = Some(rx);
    }

    fn snapshot(&mut self) {
        let (w, h) = (self.app.engine.w, self.app.engine.h);
        let data = self.app.engine.read_bent();
        let dir = pictures_dir();
        let name = format!("bummybend-{}.png", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()));
        let res = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| {
            let file = std::fs::File::create(dir.join(&name)).map_err(|e| e.to_string())?;
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().and_then(|mut wr| wr.write_image_data(&data)).map_err(|e| e.to_string())
        });
        self.app.model.status = match res { Ok(()) => format!("saved {}", dir.join(name).display()), Err(e) => format!("snapshot failed: {e}") };
    }

    fn handle_actions(&mut self) {
        for a in self.app.take_actions() {
            match a {
                Action::OpenSource { second: false, target } => {
                    self.app.model.capmode.clear();
                    self.open_source(&target);
                }
                Action::OpenSource { second: true, target } => {
                    self.app.model.src2 = target;
                    self.open_source2();
                }
                Action::PickVideo { second } => self.file_dialog(if second { "video2" } else { "video" }),
                Action::Rescan => self.refresh_lists(),
                Action::CapMode(_) => {
                    let t = self.app.model.target.clone();
                    self.open_source(&t);
                }
                Action::Screen { controls, monitor } => {
                    self.place(controls, monitor);
                    if !controls {
                        self.app.wanted_out_screen = Some(monitor);
                    }
                }
                Action::ToggleFullscreen => self.toggle_fullscreen(),
                Action::Snapshot => self.snapshot(),
                Action::AudioIn(_) => self.audio_in = None, // reopened on the next frame it is needed
                Action::Restart => {
                    let t = self.app.model.target.clone();
                    self.open_source(&t);
                    self.open_source2();
                }
                Action::ExportBindings => self.file_dialog("export"),
                Action::ImportBindings => self.file_dialog("import"),
            }
        }
        if let Some(rx) = &self.dialog {
            if let Ok((kind, path)) = rx.try_recv() {
                self.dialog = None;
                if let Some(p) = path {
                    let m = &mut self.app.model;
                    match kind.as_str() {
                        "export" => m.status = m.midi.save(&p.with_extension("json")).map_or_else(|e| format!("export failed: {e}"), |_| format!("exported bindings to {}", p.display())),
                        "import" => m.status = m.midi.load(&p).map_or_else(|e| format!("import failed: {e}"), |_| "imported bindings".into()),
                        "video2" => {
                            m.src2 = p.to_string_lossy().to_string();
                            self.open_source2();
                        }
                        _ => {
                            m.capmode.clear();
                            self.open_source(&p.to_string_lossy());
                        }
                    }
                }
            }
        }
    }

    fn tick(&mut self, fps: f32) {
        // the output is paced by the input: wait for the next frame from the card (or one frame period)
        let live = self.source.as_ref().is_some_and(|s| s.error().is_empty()) && !self.app.model.patch.freeze;
        if live {
            self.wake.wait(Duration::from_secs_f32(1.25 / fps));
        } else {
            let now = Instant::now();
            if self.next_tick > now {
                std::thread::sleep(self.next_tick - now);
            }
            self.next_tick = Instant::now().max(self.next_tick) + Duration::from_secs_f32(1.0 / fps);
        }
        self.update_stages();
        self.update_audio();
        if let Some(s) = &self.source {
            if let Some((f, n)) = s.latest(&mut self.seen) {
                self.skipped_sec += n.saturating_sub(1) as u32;
                self.app.push_frame(f);
            }
        }
        // a capture card that dropped out (re-plugged, cable knocked) is reopened by itself
        if self.source.as_ref().is_some_and(|s| s.live && !s.error().is_empty()) && self.last_retry.elapsed().as_secs_f32() > 2.0 {
            self.last_retry = Instant::now();
            let t = self.app.model.target.clone();
            self.open_source(&t);
        }
        if let Some(s) = &self.source2 {
            if let Some((f, _)) = s.latest(&mut self.seen2) {
                self.app.push_frame2(f);
            }
        }
        while let Ok((port, msg)) = self.midi.rx.try_recv() {
            self.app.midi(&port, msg);
        }
        let ports = self.midi.ports();
        if ports != self.app.model.midi_ports {
            println!("[midi] controllers: {}", if ports.is_empty() { "none".into() } else { ports.join(", ") });
            self.app.model.midi.resend_lights(); // a controller that just appeared gets its button lights
            self.app.model.midi_ports = ports;
        }
        for msg in self.app.model.midi.take_out() {
            self.midi.send(msg);
        }
        let mut errors = Vec::new();
        if !source::have_ffmpeg() {
            errors.push("ffmpeg was not found: cameras, capture cards and videos need it".to_string());
        }
        for s in [&self.source, &self.source2].into_iter().flatten() {
            let e = s.error();
            if !e.is_empty() {
                errors.push(e.chars().take(70).collect());
            }
        }
        self.app.model.stats.errors = errors;
        if self.sec.elapsed().as_secs_f32() >= 1.0 {
            self.app.count_skipped(self.skipped_sec);
            self.skipped_sec = 0;
            self.sec = Instant::now();
        }

        self.frames += 1;
        if self.auto_place > 0 {
            self.auto_place -= 1;
            if self.auto_place == 0 {
                self.refresh_monitors();
                // with a second screen plugged in, the output goes fullscreen on it; controls stay a window
                let n = self.monitors().len();
                if n > 1 {
                    // the controls belong on the device's own screen (desktops may open them anywhere)
                    if let Some(home) = self.monitors().get(self.app.model.builtin_screen) {
                        let p = home.position();
                        self.ui.window.set_outer_position(winit::dpi::PhysicalPosition::new(p.x, p.y));
                        self.ui.window.set_maximized(true);
                    }
                    let want = match self.app.wanted_out_screen { Some(None) => None, Some(Some(i)) if i < n => Some(i), _ => Some(self.default_out_screen()) };
                    if want.is_some() {
                        self.place(false, want);
                    }
                    if let Some(Some(i)) = self.app.wanted_ui_screen.filter(|u| *u != want && u.is_some_and(|i| i < n)) {
                        self.place(true, Some(i));
                    }
                }
            }
        }

        let (ow, oh) = (self.out.config.width, self.out.config.height);
        self.app.bend(ow, oh);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let out_tex = self.out.frame(&self.device);
        if let Some(t) = &out_tex {
            let v = t.texture.create_view(&Default::default());
            self.app.draw_output(&mut enc, &v, self.out.config.format);
        }
        // the controls redraw at half the output rate: plenty for knobs, and it leaves the GPU to the effects
        let ui_tex = if self.frames % 2 == 0 { self.ui.frame(&self.device) } else { None };
        let mut extra = Vec::new();
        if let Some(t) = &ui_tex {
            let v = t.texture.create_view(&Default::default());
            // Linux desktops report display scaling unreliably through X11; like the original app, draw at
            // 1:1 there and leave the size to the UI - / + buttons. macOS and Windows scale factors are exact.
            let scale = if cfg!(target_os = "linux") { 1.0 } else { self.ui.window.scale_factor() as f32 };
            extra = self.app.draw_controls(&mut enc, &v, [self.ui.config.width, self.ui.config.height], scale);
        }
        self.queue.submit(extra.into_iter().chain([enc.finish()]));
        if let Some(t) = out_tex {
            self.queue.present(t);
        }
        if let Some(t) = ui_tex {
            self.queue.present(t);
        }
        self.handle_actions();
        if self.last_stats.elapsed().as_secs_f32() >= 5.0 {
            self.last_stats = Instant::now();
            let s = &self.app.model.stats;
            let on: Vec<String> = self.app.model.active().iter().map(|e| e.id.clone()).collect();
            println!("[stats] out {:.1} fps  in {:.1} fps  last sec: {} skipped {} late worst {:.1} ms  total {} skipped / {} late of {}  res {}  on: {}",
                     s.out_fps, s.in_fps, s.skipped, s.late, s.worst_ms, s.total_skipped, s.total_late, s.total_frames, self.app.model.patch.res,
                     if on.is_empty() { "-".into() } else { on.join(",") });
            let m = &self.app.model.midi;
            if !m.last.is_empty() {
                println!("[midi] last: {}  bindings: {}  latched: {}", m.last, m.bindings.len(), m.latched.len());
            }
        }
    }

    fn key(&mut self, key: &Key) {
        match key {
            Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
            Key::Named(NamedKey::Escape) => {
                if self.app.model.out_screen.is_some() {
                    self.place(false, None);
                }
            }
            Key::Named(NamedKey::Space) => self.app.model.patch.freeze = !self.app.model.patch.freeze,
            Key::Character(c) => match c.to_lowercase().as_str() {
                "f" => self.toggle_fullscreen(),
                "r" => self.app.command("random"),
                "k" => self.app.command("kill"),
                "p" => self.snapshot(),
                "i" => {
                    self.refresh_lists();
                    self.app.model.popup = bummycore::ui::Popup::Input;
                }
                _ => {}
            },
            _ => {}
        }
    }
}

impl ApplicationHandler for Shell {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.run.is_some() {
            return;
        }
        let out_w = Arc::new(el.create_window(Window::default_attributes().with_title("bummybend OUTPUT").with_inner_size(LogicalSize::new(960.0, 540.0))).expect("window"));
        let ui_w = Arc::new(el.create_window(Window::default_attributes().with_title("bummybend CONTROLS").with_inner_size(LogicalSize::new(1280.0, 760.0))).expect("window"));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let opened = Win::new(&instance, out_w).and_then(|out| Ok((out, Win::new(&instance, ui_w)?))).and_then(|(out, ui)| {
            let gpu = bummycore::block_on(bummycore::engine::request_device(&instance, Some(&out.surface)))?;
            Ok((out, ui, gpu))
        });
        let (mut out, mut ui, (adapter, device, queue)) = match opened {
            Ok(o) => o,
            Err(e) => {
                // started from an icon there is no console to read: say it in a window
                let needs = if cfg!(target_os = "macos") { "a Mac with Metal" }
                            else if cfg!(windows) { "a graphics driver with Vulkan: install the current NVIDIA, AMD or Intel driver" }
                            else { "a graphics driver with Vulkan" };
                let text = format!("bummybend could not open a GPU.\n\n{e}\n\nIt needs {needs}.");
                eprintln!("{text}");
                rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("bummybend").set_description(text).show();
                el.exit();
                return;
            }
        };
        out.configure(&device, &adapter, std::env::var("BUMMY_VSYNC").map_or(true, |v| v != "0"));
        ui.configure(&device, &adapter, false);
        let mut app = App::new(device.clone(), queue.clone(), ui.config.format, data_dir());
        if let Some(r) = &self.args.res {
            if bummycore::meta::META.resolutions.contains(r) {
                app.model.patch.res = r.clone();
            }
        }
        let info = adapter.get_info();
        println!("bummybend on {} ({:?}), f16={}", info.name, info.backend, app.engine.half);
        let now = Instant::now();
        let mut run = Running {
            adapter, device, queue, out, ui, app, source: None, source2: None, seen: 0, seen2: 0, wake: Arc::new(Wake::default()),
            midi: midi_io::MidiIo::start(), cursor: (0.0, 0.0), finger: None, frames: 0, auto_place: 30, last_scan: now,
            dialog: None, skipped_sec: 0, sec: now, last_stats: now, next_tick: now,
            audio_in: None, audio_out: None, h264: None, last_retry: now,
        };
        run.refresh_lists();
        run.refresh_monitors();
        let known = |r: &Running, t: &str| {
            let m = &r.app.model;
            !t.is_empty() && (m.devices.iter().chain(&m.files).any(|s| s.target == t) || (!source::is_live(t) && std::path::Path::new(t).exists()))
        };
        let saved = run.app.model.target.clone();
        let target = self.args.source.clone().or(Some(saved).filter(|t| known(&run, t))).unwrap_or_else(|| run.default_source());
        run.open_source(&target);
        let second = run.app.model.src2.clone();
        if !known(&run, &second) {
            run.app.model.src2.clear();
        }
        run.open_source2();
        if let Some(s) = &self.args.scene {
            run.app.load_scene(s);
        }
        self.run = Some(run);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(r) = self.run.as_mut() else { return };
        let is_ui = id == r.ui.window.id();
        match event {
            WindowEvent::CloseRequested => {
                r.app.flush();
                r.source = None;
                r.source2 = None;
                el.exit();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                let (device, adapter) = (r.device.clone(), r.adapter.clone());
                if is_ui { r.ui.configure(&device, &adapter, false) } else { r.out.configure(&device, &adapter, std::env::var("BUMMY_VSYNC").map_or(true, |v| v != "0")) }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && !event.repeat => r.key(&event.logical_key),
            WindowEvent::CursorMoved { position, .. } if is_ui => {
                r.cursor = (position.x as f32, position.y as f32);
                r.app.pointer_moved(r.cursor.0, r.cursor.1);
            }
            WindowEvent::CursorLeft { .. } if is_ui => r.app.pointer_gone(),
            WindowEvent::MouseInput { state, button, .. } if is_ui => {
                if matches!(button, MouseButton::Left | MouseButton::Right) {
                    r.app.pointer_button(r.cursor.0, r.cursor.1, button == MouseButton::Right, state == ElementState::Pressed);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if is_ui => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x * 50.0, y * 50.0),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32),
                };
                r.app.scroll(dx, dy);
            }
            WindowEvent::Touch(t) if is_ui => {
                let phase = match t.phase { TouchPhase::Started => 0, TouchPhase::Moved => 1, TouchPhase::Ended => 2, TouchPhase::Cancelled => 3 };
                if phase == 0 && r.finger.is_none() {
                    r.finger = Some(t.id);
                }
                let primary = r.finger == Some(t.id);
                r.app.touch(t.id, phase, t.location.x as f32, t.location.y as f32, primary);
                if primary && phase >= 2 {
                    r.finger = None;
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if QUIT.load(std::sync::atomic::Ordering::Relaxed) {
            // Ctrl-C / kill: leave the same way as closing the window (state saved, GPU clock restored)
            if let Some(r) = self.run.as_mut() {
                r.app.flush();
                r.source = None;
                r.source2 = None;
            }
            el.exit();
            return;
        }
        if let Some(r) = self.run.as_mut() {
            r.tick(self.args.fps);
        }
    }
}

static QUIT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let opt = |name: &str| argv.iter().position(|a| a == name).and_then(|i| argv.get(i + 1)).cloned();
    if let Some(out) = opt("--still").or(opt("--ui-shot")) {
        // pictures for the docs, from the real engine and UI (see shots.rs)
        let Some(src) = opt("--source") else {
            println!("--still / --ui-shot need --source VIDEO");
            std::process::exit(1);
        };
        let at = opt("--at").and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let patch = opt("--patch");
        let done = if argv.iter().any(|a| a == "--still") {
            shots::still(&out, &src, at, &opt("--res").unwrap_or("1920x1080".into()), patch.as_deref())
        } else {
            shots::ui(&out, &src, at, &opt("--size").unwrap_or("1280x760".into()), opt("--scale").and_then(|v| v.parse().ok()).unwrap_or(2.0),
                      opt("--tab").as_deref(), patch.as_deref(), argv.iter().any(|a| a == "--phone"), opt("--learn").as_deref())
        };
        match done {
            Ok(()) => println!("wrote {out}"),
            Err(e) => {
                println!("failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(res) = opt("--bench") {
        // development: GPU milliseconds per frame of every effect alone, at WxH
        let (w, h) = res.split_once('x').map(|(w, h)| (w.parse().unwrap_or(1920), h.parse().unwrap_or(1080))).unwrap_or((1920, 1080));
        match bummycore::selftest::bench(w, h, None, |_| {}) {
            Ok(rows) => rows.iter().for_each(|(name, ms)| println!("{ms:8.1} ms  {name}")),
            Err(e) => println!("no usable GPU: {e}"),
        }
        return;
    }
    if let Some(patch) = opt("--fingerprint") {
        // development: the fingerprint of one patch on this GPU, to compare with another machine's
        println!("{}", bummycore::selftest::fingerprint_of(&patch).unwrap_or_else(|e| e));
        return;
    }
    if argv.iter().any(|a| a == "--selftest") {
        // no windows (used by CI on each packaged build): ffmpeg must answer, the H.264 effects must work
        // through it, and every reference patch must match on the GPU.
        // Exit 0: all good. 1: something failed. 2: all good except that this machine has no usable GPU.
        let ffmpeg_ok = source::have_ffmpeg();
        println!("ffmpeg: {}", if ffmpeg_ok { source::ffmpeg().display().to_string() } else { "MISSING".into() });
        let codec_ok = ffmpeg_ok && match codec::selftest() {
            Ok(s) => {
                println!("H.264 effects: {s}");
                true
            }
            Err(e) => {
                println!("H.264 effects: FAILED: {e}");
                false
            }
        };
        match bummycore::selftest::run_headless(opt("--selftest").as_deref().filter(|c| !c.starts_with("--"))) {
            Ok(r) => {
                println!("{}", r.summary());
                std::process::exit(if r.ok() && codec_ok { 0 } else { 1 });
            }
            Err(e) => {
                println!("no usable GPU: {e}");
                std::process::exit(if codec_ok { 2 } else { 1 });
            }
        }
    }
    if argv.iter().any(|a| a == "--help" || a == "-h") {
        println!("bummybend: live databending\n  --source /dev/videoN | avfoundation:NAME | dshow:NAME | FILE\n  --res WxH      bend resolution\n  --scene NAME   start with a saved scene\n  --fps N        output frame rate (60)\n  --selftest     run every reference patch on the GPU and exit");
        return;
    }
    let args = Args { source: opt("--source"), res: opt("--res"), scene: opt("--scene"), fps: opt("--fps").and_then(|f| f.parse().ok()).unwrap_or(60.0) };
    let mut builder = EventLoop::builder();
    // On Linux, open windows through X11 (XWayland under a Wayland desktop like the Deck's): Wayland lets an
    // app neither place its windows nor reliably go fullscreen on a chosen screen. BUMMY_WAYLAND=1 opts out.
    #[cfg(target_os = "linux")]
    if std::env::var("BUMMY_WAYLAND").map_or(true, |v| v != "1") && std::env::var_os("DISPLAY").is_some() {
        use winit::platform::x11::EventLoopBuilderExtX11;
        builder.with_x11();
    }
    let event_loop = builder.build().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let _ = ctrlc::set_handler(|| QUIT.store(true, std::sync::atomic::Ordering::Relaxed));
    gpu_clock("high");
    let mut shell = Shell { args, run: None };
    let result = event_loop.run_app(&mut shell);
    drop(shell); // stops ffmpeg and the sound helpers
    gpu_clock("auto");
    result.expect("run");
}
