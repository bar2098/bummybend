//! bummybend on iOS. The Swift side (ios/app) owns the screens, the cameras, files and MIDI, and calls in here
//! through the C functions declared in ios/bummy.h; everything else is the shared core.
#![cfg(target_os = "ios")]

use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, Once};

use bummycore::app::App;
use bummycore::convert::{self, Plane, Target};
use bummycore::midi::Parser;
use bummycore::ui::{Action, Source};
use bummycore::wgpu;

struct Screen {
    surface: wgpu::Surface<'static>, // keeps its CAMetalLayer alive
    config: wgpu::SurfaceConfiguration,
}

struct State {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    app: App,
    main: Option<Screen>,
    out: Option<Screen>,
    scale: f32,
    finger: Option<u64>,
    to_swift: VecDeque<String>,
    parsers: HashMap<String, Parser>,
    heard: Vec<String>,
    frames: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The newest input frame, waiting for the renderer. Capture threads must never wait on `STATE`: the renderer
/// holds it while it draws, which includes waiting for the screen's refresh.
static FRAME: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static FRAMES_IN: AtomicU32 = AtomicU32::new(0);

fn deliver(frame: Vec<u8>) {
    FRAMES_IN.fetch_add(1, Ordering::Relaxed);
    *FRAME.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
}
// the bend format, readable by capture threads without waiting for the renderer
static FMT_W: AtomicU32 = AtomicU32::new(1920);
static FMT_H: AtomicU32 = AtomicU32::new(1080);
static FMT_YUV: AtomicU32 = AtomicU32::new(0);

fn target() -> Target {
    Target { w: FMT_W.load(Ordering::Relaxed), h: FMT_H.load(Ordering::Relaxed), yuv: FMT_YUV.load(Ordering::Relaxed) != 0 }
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

/// The core's log lines go to stderr: Xcode's console and `devicectl device process launch --console` show them.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("bummybend {}: {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if log::set_logger(&Stderr).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
        std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));
    });
}

unsafe fn string(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
}

/// A string for Swift, which gives it back to `bummy_free`.
fn c_string(s: String) -> *mut c_char {
    CString::new(s.replace('\0', " ")).map_or(std::ptr::null_mut(), CString::into_raw)
}

unsafe fn bytes<'a>(p: *const u8, len: usize) -> &'a [u8] {
    if p.is_null() { &[] } else { std::slice::from_raw_parts(p, len) }
}

unsafe fn screen(instance: &wgpu::Instance, layer: *mut c_void) -> Option<wgpu::Surface<'static>> {
    instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer)).map_err(|e| log::error!("surface: {e}")).ok()
}

fn configure(surface: &wgpu::Surface<'static>, adapter: &wgpu::Adapter, device: &wgpu::Device, w: u32, h: u32) -> wgpu::SurfaceConfiguration {
    let caps = surface.get_capabilities(adapter);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format: caps.formats.iter().copied().find(|f| !f.is_srgb()).unwrap_or(caps.formats[0]),
        width: w.max(1),
        height: h.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        color_space: Default::default(),
    };
    surface.configure(device, &config);
    config
}

/// The controls layer (a CAMetalLayer) was created or resized (the device was turned), or (layer == null) is
/// going away. `w`, `h` in pixels; `scale`: pixels per point. Returns null, or why bummybend can't run here.
#[no_mangle]
pub unsafe extern "C" fn bummy_surface(layer: *mut c_void, w: u32, h: u32, scale: f32, data_dir: *const c_char) -> *mut c_char {
    init();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if layer.is_null() {
        if let Some(s) = guard.as_mut() {
            s.main = None;
            s.app.flush();
        }
        return std::ptr::null_mut();
    }
    if guard.is_none() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Some(surf) = screen(&instance, layer) else { return c_string("Metal would not give this screen a surface.".into()) };
        let (adapter, device, queue) = match bummycore::block_on(bummycore::engine::request_device(&instance, Some(&surf))) {
            Ok(g) => g,
            Err(e) => {
                log::error!("{e}");
                return c_string(e);
            }
        };
        let config = configure(&surf, &adapter, &device, w, h);
        let mut app = App::new(device.clone(), queue.clone(), config.format, PathBuf::from(string(data_dir)));
        app.model.single_window = true;
        // not on phones yet: the ffmpeg-based codec effects, and the sound and second-source effects
        app.model.hidden = ["CPU_STAGE", "NEEDS_AUDIO", "NEEDS_SRC2"].iter().flat_map(|s| bummycore::meta::META.set(s).iter().cloned()).collect();
        if !app.data_dir.join("app.json").exists() {
            app.model.patch.res = "1280x720".into(); // first run on a phone: a safe size; 1080p is under BEND RES
        }
        let (w0, h0, yuv0) = app.frame_format();
        FMT_W.store(w0, Ordering::Relaxed);
        FMT_H.store(h0, Ordering::Relaxed);
        FMT_YUV.store(yuv0 as u32, Ordering::Relaxed);
        let info = adapter.get_info();
        log::info!("bummybend on {} ({:?}), f16={}", info.name, info.backend, app.engine.half);
        app.model.stats.gpu = info.name;
        *guard = Some(State { instance, adapter, device, queue, app, main: Some(Screen { surface: surf, config }), out: None, scale,
                              finger: None, to_swift: VecDeque::new(), parsers: HashMap::new(), heard: Vec::new(), frames: 0 });
        return std::ptr::null_mut();
    }
    let s = guard.as_mut().unwrap();
    s.scale = scale;
    s.main = None; // drop the old surface before making one for the layer's new size
    if let Some(surf) = screen(&s.instance, layer) {
        let config = configure(&surf, &s.adapter, &s.device, w, h);
        s.main = Some(Screen { surface: surf, config });
    }
    std::ptr::null_mut()
}

/// The external (HDMI) display's CAMetalLayer, `w` x `h` pixels; null when it is unplugged.
#[no_mangle]
pub unsafe extern "C" fn bummy_output(layer: *mut c_void, w: u32, h: u32) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    s.out = None;
    if !layer.is_null() {
        if let Some(surf) = screen(&s.instance, layer) {
            let config = configure(&surf, &s.adapter, &s.device, w, h);
            s.out = Some(Screen { surface: surf, config });
        }
    }
    s.app.model.out_screen = s.out.as_ref().map(|_| 1);
}

fn acquire(sc: &Screen, device: &wgpu::Device) -> Option<wgpu::SurfaceTexture> {
    match sc.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            sc.surface.configure(device, &sc.config);
            None
        }
        _ => None,
    }
}

/// One frame: bend, draw the controls, draw the output on the external display. Called by the display link,
/// which also sets the pace (60 a second at most).
#[no_mangle]
pub extern "C" fn bummy_render() {
    with(|s| {
        s.frames += 1;
        let (w, h, yuv) = s.app.frame_format();
        FMT_W.store(w, Ordering::Relaxed);
        FMT_H.store(h, Ordering::Relaxed);
        FMT_YUV.store(yuv as u32, Ordering::Relaxed);
        let arrived = FRAMES_IN.swap(0, Ordering::Relaxed);
        if let Some(f) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).take() {
            s.app.push_frame(f);
            s.app.count_input(arrived.saturating_sub(1)); // the frames that came and went between two draws
        }
        let (ow, oh) = s.out.as_ref().map_or((0, 0), |o| (o.config.width, o.config.height));
        s.app.bend(ow, oh);
        let mut enc = s.device.create_command_encoder(&Default::default());
        let out_tex = s.out.as_ref().and_then(|o| acquire(o, &s.device).map(|t| (t, o.config.format)));
        if let Some((t, format)) = &out_tex {
            let v = t.texture.create_view(&Default::default());
            s.app.draw_output(&mut enc, &v, *format);
        }
        let ui_tex = s.main.as_ref().and_then(|m| acquire(m, &s.device).map(|t| (t, [m.config.width, m.config.height])));
        let mut extra = Vec::new();
        if let Some((t, size)) = &ui_tex {
            let v = t.texture.create_view(&Default::default());
            extra = s.app.draw_controls(&mut enc, &v, *size, s.scale);
        }
        s.queue.submit(extra.into_iter().chain([enc.finish()]));
        if let Some((t, _)) = out_tex {
            s.queue.present(t);
        }
        if let Some((t, _)) = ui_tex {
            s.queue.present(t);
        }
        for a in s.app.take_actions() {
            match a {
                Action::OpenSource { target, .. } => s.to_swift.push_back(format!("open\t{target}")),
                Action::PickVideo { .. } => s.to_swift.push_back("pick".into()),
                Action::Rescan => s.to_swift.push_back("rescan".into()),
                Action::Snapshot => s.app.model.status = "Snapshots are not on iOS yet.".into(),
                Action::ExportBindings => s.to_swift.push_back("export".into()),
                Action::ImportBindings => s.to_swift.push_back("import".into()),
                _ => {}
            }
        }
        if s.frames % 300 == 0 {
            let st = &s.app.model.stats;
            let on: Vec<String> = s.app.model.active().iter().map(|e| e.id.clone()).collect();
            log::info!("[stats] out {:.1} fps  in {:.1} fps  gpu {:.1} ms  late {}  res {}  on: {}  | {}", st.out_fps, st.in_fps, st.gpu_ms, st.late,
                       s.app.model.patch.res, if on.is_empty() { "-".into() } else { on.join(",") }, s.app.model.status.chars().take(80).collect::<String>());
        }
        for m in s.app.model.midi.take_out() {
            s.to_swift.push_back(format!("midi\t{}\t{}\t{}", m[0], m[1], m[2]));
        }
    });
}

/// The next thing the Swift side must do ("open\t<target>", "pick", "rescan", "import", "export",
/// "midi\t<3 bytes>"), or null.
#[no_mangle]
pub extern "C" fn bummy_poll() -> *mut c_char {
    with(|s| s.to_swift.pop_front()).flatten().map_or(std::ptr::null_mut(), c_string)
}

/// Give back a string returned by one of these functions.
#[no_mangle]
pub unsafe extern "C" fn bummy_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

/// phase: 0 down, 1 move, 2 up, 3 cancel. x, y in pixels of the controls layer.
#[no_mangle]
pub extern "C" fn bummy_touch(id: u64, phase: u32, x: f32, y: f32) {
    with(|s| {
        if phase == 0 && s.finger.is_none() {
            s.finger = Some(id);
        }
        let primary = s.finger == Some(id);
        s.app.touch(id, phase, x, y, primary);
        if primary && phase >= 2 {
            s.finger = None;
        }
    });
}

/// A camera or decoder frame as two planes of YUV 4:2:0 (NV12: CoreVideo's 420YpCbCr8BiPlanarVideoRange).
#[no_mangle]
pub unsafe extern "C" fn bummy_frame_nv12(y: *const u8, y_len: usize, y_row: usize, uv: *const u8, uv_len: usize, uv_row: usize, w: u32, h: u32) {
    let (yb, uvb) = (bytes(y, y_len), bytes(uv, uv_len));
    deliver(convert::yuv420(target(), w, h,
                            Plane { data: yb, row_stride: y_row, pixel_stride: 1 },
                            Plane { data: uvb, row_stride: uv_row, pixel_stride: 2 },
                            Plane { data: uvb.get(1..).unwrap_or(&[]), row_stride: uv_row, pixel_stride: 2 }));
}

/// A camera or decoder frame as BGRA pixels (CoreVideo's 32BGRA), for sources that offer no 4:2:0.
#[no_mangle]
pub unsafe extern "C" fn bummy_frame_bgra(data: *const u8, len: usize, row: usize, w: u32, h: u32) {
    deliver(convert::rgba(target(), w, h, bytes(data, len), row, true));
}

/// Raw MIDI 1.0 bytes from a controller.
#[no_mangle]
pub unsafe extern "C" fn bummy_midi(port: *const c_char, data: *const u8, len: usize) {
    let (port, data) = (string(port), bytes(data, len));
    with(|s| {
        let mut msgs = Vec::new();
        s.parsers.entry(port.clone()).or_default().feed(data, |m| msgs.push(m));
        if !msgs.is_empty() && !s.heard.contains(&port) {
            log::info!("midi: first message from {port}: {:02x?} ({} bindings loaded)", msgs[0], s.app.model.midi.bindings.len());
            s.heard.push(port.clone());
        }
        for m in msgs {
            s.app.midi(&port, m);
        }
    });
}

fn sources(lines: &str) -> Vec<Source> {
    lines.lines().filter_map(|l| l.split_once('\t')).map(|(label, target)| Source { label: label.into(), target: target.into(), modes: vec![] }).collect()
}

/// Lists and labels from the Swift side. kind: "sources" (cameras and capture cards) and "files" (videos), both
/// lines of "label\ttarget"; "midi" (lines of names); "target" (the open source); "status" (a message for the
/// user); "source" (a description of the open source); "errors" (lines); "patch" and "bindings" (see below).
#[no_mangle]
pub unsafe extern "C" fn bummy_info(kind: *const c_char, value: *const c_char) {
    let (kind, value) = (string(kind), string(value));
    with(|s| {
        let m = &mut s.app.model;
        match kind.as_str() {
            "sources" => m.devices = sources(&value),
            "files" => m.files = sources(&value),
            "midi" => {
                let ports: Vec<String> = value.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
                if ports != m.midi_ports {
                    log::info!("midi: controllers: {}", if ports.is_empty() { "none".into() } else { ports.join(", ") });
                    m.midi.resend_lights();
                    m.midi_ports = ports;
                }
            }
            "target" => m.target = value,
            // a patch to start with ({"phaser": 1.0, "res": "1920x1080"}): automated tests launch the app with one
            "patch" => match serde_json::from_str::<serde_json::Value>(&value) {
                Ok(v) => {
                    let res = m.patch.res.clone();
                    m.patch.apply(&v);
                    if m.patch.res != res {
                        m.actions.push(Action::Restart);
                    }
                    log::info!("patch applied: {value}");
                }
                Err(e) => log::warn!("patch ignored: {e}"),
            },
            // a bindings file the user picked: its text
            "bindings" => match serde_json::from_str::<serde_json::Value>(&value) {
                Ok(v) if v.get("bindings").is_some() || v.as_object().is_some_and(|o| o.keys().any(|k| k.matches(':').count() == 2)) => {
                    m.midi.from_json(&v);
                    m.status = format!("imported {} bindings", m.midi.bindings.len());
                    log::info!("midi: imported {} bindings", m.midi.bindings.len());
                }
                _ => m.status = "that file is not a bummybend bindings file".into(),
            },
            "status" => m.status = value,
            "source" => m.stats.source = value,
            "errors" => m.stats.errors = value.lines().filter(|l| !l.is_empty()).map(str::to_string).collect(),
            _ => {}
        }
    });
}

/// The MIDI bindings as the text of a bindings file (for EXPORT).
#[no_mangle]
pub extern "C" fn bummy_bindings() -> *mut c_char {
    c_string(with(|s| serde_json::to_string_pretty(&s.app.model.midi.to_json()).unwrap_or_default()).unwrap_or_default())
}

/// The saved input from the last run ("" if none).
#[no_mangle]
pub extern "C" fn bummy_saved_target() -> *mut c_char {
    c_string(with(|s| s.app.model.target.clone()).unwrap_or_default())
}

/// Every reference patch through this device's GPU. Returns the summary line.
#[no_mangle]
pub extern "C" fn bummy_selftest() -> *mut c_char {
    init();
    let text = match bummycore::selftest::run_headless(None) {
        Ok(r) => format!("{}{}", if r.ok() { "PASS " } else { "FAIL " }, r.summary()),
        Err(e) => format!("FAIL no usable GPU: {e}"),
    };
    log::info!("selftest: {text}");
    c_string(text)
}
