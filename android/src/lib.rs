//! bummybend on Android. The Java side (android/java) owns the screens, the camera, USB, MIDI and files, and
//! calls in here; everything else is the shared core.
#![cfg(target_os = "android")]

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bummycore::app::App;
use bummycore::convert::{self, Plane, Target};
use bummycore::midi::Parser;
use bummycore::ui::{Action, Source};
use bummycore::wgpu;
use jni::objects::{JByteArray, JByteBuffer, JClass, JObject, JString};
use jni::sys::{jfloat, jint, jlong, jstring};
use jni::JNIEnv;
use ndk::native_window::NativeWindow;

struct Screen {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _window: NativeWindow, // must outlive the surface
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
    finger: Option<i64>,
    to_java: VecDeque<String>,
    parsers: HashMap<String, Parser>,
    heard: Vec<String>,
    last_frame: Instant,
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

fn string(env: &mut JNIEnv, s: &JString) -> String {
    if s.is_null() { String::new() } else { env.get_string(s).map(|v| v.into()).unwrap_or_default() }
}

fn screen(instance: &wgpu::Instance, env: &JNIEnv, surface: &JObject) -> Option<(wgpu::Surface<'static>, NativeWindow)> {
    let window = unsafe { NativeWindow::from_surface(env.get_raw() as *mut _, surface.as_raw() as *mut _) }?;
    let handle = wgpu::rwh::AndroidNdkWindowHandle::new(window.ptr().cast());
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(wgpu::rwh::RawDisplayHandle::Android(wgpu::rwh::AndroidDisplayHandle::new())),
        raw_window_handle: wgpu::rwh::RawWindowHandle::AndroidNdk(handle),
    };
    let surface = unsafe { instance.create_surface_unsafe(target) }.map_err(|e| log::error!("surface: {e}")).ok()?;
    Some((surface, window))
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

/// The controls surface was created, resized, or (surface == null) is going away.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_surface<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, surface: JObject<'l>, w: jint, h: jint, scale: jfloat, data_dir: JString<'l>) {
    let _ = android_logger::init_once(android_logger::Config::default().with_tag("bummybend").with_max_level(log::LevelFilter::Info));
    std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));
    let dir = string(&mut env, &data_dir);
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if surface.is_null() {
        if let Some(s) = guard.as_mut() {
            s.main = None;
            s.app.flush();
        }
        return;
    }
    if guard.is_none() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Some((surf, window)) = screen(&instance, &env, &surface) else { return };
        let (adapter, device, queue) = match bummycore::block_on(bummycore::engine::request_device(&instance, Some(&surf))) {
            Ok(g) => g,
            Err(e) => {
                log::error!("{e}");
                let _ = env.throw_new("java/lang/RuntimeException", e);
                return;
            }
        };
        let config = configure(&surf, &adapter, &device, w as u32, h as u32);
        let mut app = App::new(device.clone(), queue.clone(), config.format, PathBuf::from(dir));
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
        *guard = Some(State { instance, adapter, device, queue, app, main: Some(Screen { surface: surf, config, _window: window }), out: None,
                              scale, finger: None, to_java: VecDeque::new(), parsers: HashMap::new(), heard: Vec::new(), last_frame: Instant::now(), frames: 0 });
        return;
    }
    let s = guard.as_mut().unwrap();
    s.scale = scale;
    s.main = None; // drop the old surface before making one for the new window
    if let Some((surf, window)) = screen(&s.instance, &env, &surface) {
        let config = configure(&surf, &s.adapter, &s.device, w as u32, h as u32);
        s.main = Some(Screen { surface: surf, config, _window: window });
    }
}

/// The HDMI / external display's surface (null when it is unplugged).
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_output<'l>(env: JNIEnv<'l>, _c: JClass<'l>, surface: JObject<'l>, w: jint, h: jint) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    s.out = None;
    if !surface.is_null() {
        if let Some((surf, window)) = screen(&s.instance, &env, &surface) {
            let config = configure(&surf, &s.adapter, &s.device, w as u32, h as u32);
            s.out = Some(Screen { surface: surf, config, _window: window });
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

/// One frame: bend, draw the controls, draw the output on the external display. Called on the render thread.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_render<'l>(_env: JNIEnv<'l>, _c: JClass<'l>) {
    // 60 a second at most, whatever the screen's refresh rate
    let wait = with(|s| Duration::from_micros(16_000).saturating_sub(s.last_frame.elapsed())).unwrap_or_default();
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }
    with(|s| {
        s.last_frame = Instant::now();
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
                Action::OpenSource { target, .. } => s.to_java.push_back(format!("open\t{target}")),
                Action::PickVideo { .. } => s.to_java.push_back("pick".into()),
                Action::Rescan => s.to_java.push_back("rescan".into()),
                // the bend resolution changed: the source is reopened so it delivers that size
                Action::Restart => s.to_java.push_back("restart".into()),
                Action::Snapshot => s.app.model.status = "Snapshots are not on Android yet.".into(),
                Action::ExportBindings => s.to_java.push_back("export".into()),
                Action::ImportBindings => s.to_java.push_back("import".into()),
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
            s.to_java.push_back(format!("midi\t{}\t{}\t{}", m[0], m[1], m[2]));
        }
    });
}

/// The next thing the Java side must do ("open\t<target>", "pick", "rescan", "restart", "import", "export",
/// "midi\t<3 bytes>"), or null.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_poll<'l>(env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    match with(|s| s.to_java.pop_front()).flatten() {
        Some(a) => env.new_string(a).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
        None => std::ptr::null_mut(),
    }
}

/// phase: 0 down, 1 move, 2 up, 3 cancel. x, y in pixels of the controls surface.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_touch<'l>(_env: JNIEnv<'l>, _c: JClass<'l>, id: jlong, phase: jint, x: jfloat, y: jfloat) {
    with(|s| {
        if phase == 0 && s.finger.is_none() {
            s.finger = Some(id);
        }
        let primary = s.finger == Some(id);
        s.app.touch(id as u64, phase as u32, x, y, primary);
        if primary && phase >= 2 {
            s.finger = None;
        }
    });
}

unsafe fn buffer<'a>(env: &JNIEnv, b: &JByteBuffer) -> &'a [u8] {
    match (env.get_direct_buffer_address(b), env.get_direct_buffer_capacity(b)) {
        (Ok(p), Ok(n)) if !p.is_null() => std::slice::from_raw_parts(p, n),
        _ => &[],
    }
}

/// A camera or decoder frame: three planes of YUV 4:2:0 (android.media.Image, YUV_420_888).
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_frameYuv<'l>(env: JNIEnv<'l>, _c: JClass<'l>, y: JByteBuffer<'l>, u: JByteBuffer<'l>, v: JByteBuffer<'l>,
                                                                 y_row: jint, uv_row: jint, uv_pixel: jint, w: jint, h: jint) {
    let (yb, ub, vb) = unsafe { (buffer(&env, &y), buffer(&env, &u), buffer(&env, &v)) };
    let frame = convert::yuv420(target(), w as u32, h as u32,
                                Plane { data: yb, row_stride: y_row as usize, pixel_stride: 1 },
                                Plane { data: ub, row_stride: uv_row as usize, pixel_stride: uv_pixel as usize },
                                Plane { data: vb, row_stride: uv_row as usize, pixel_stride: uv_pixel as usize });
    deliver(frame);
}

fn decode_jpeg(bytes: &[u8], t: Target) -> Option<Vec<u8>> {
    let opts = zune_jpeg::zune_core::options::DecoderOptions::default().jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::RGBA);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(bytes, opts);
    let px = dec.decode().ok()?; // a damaged picture from the card: skip it
    let (w, h) = dec.dimensions()?;
    Some(convert::rgba(t, w as u32, h as u32, &px, w * 4, false))
}

static UVC: Mutex<Option<bummy_uvc::Uvc>> = Mutex::new(None);

/// Start reading a USB capture card. `fd`: the open device from UsbDeviceConnection (Java keeps it open).
/// Returns what it is streaming ("yuyv422 1280x720@60 ..."), or "ERROR: why".
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_usbStart<'l>(env: JNIEnv<'l>, _c: JClass<'l>, fd: jint) -> jstring {
    *UVC.lock().unwrap_or_else(|e| e.into_inner()) = None; // stop an earlier stream first
    let t = target();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
    let started = bummy_uvc::Uvc::start_fd(fd, t.w, t.h, tx, |why| {
        log::warn!("usb capture: {why}");
        with(|s| s.app.model.stats.errors = vec![why]);
    });
    let text = match started {
        Ok(uvc) => {
            let mode = uvc.mode;
            log::info!("usb capture: {} ({}); offered: {}", mode.describe(), uvc.link, uvc.modes().iter().map(|m| m.describe()).collect::<Vec<_>>().join(", "));
            // frames are converted off the USB thread, so a slow frame never stalls the stream
            std::thread::spawn(move || {
                for frame in rx {
                    let t = target();
                    let out = if mode.mjpeg { decode_jpeg(&frame, t) } else { Some(convert::yuyv(t, mode.w, mode.h, &frame, mode.w as usize * 2)) };
                    if let Some(out) = out {
                        deliver(out);
                    }
                }
            });
            let text = format!("{}  ({})", mode.describe(), uvc.link.split(',').next().unwrap_or(""));
            *UVC.lock().unwrap_or_else(|e| e.into_inner()) = Some(uvc);
            text
        }
        Err(e) => {
            log::error!("usb capture: {e}");
            format!("ERROR: {e}")
        }
    };
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_usbStop<'l>(_env: JNIEnv<'l>, _c: JClass<'l>) {
    *UVC.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Raw bytes from a MIDI controller.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_midi<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, port: JString<'l>, data: JByteArray<'l>, offset: jint, count: jint) {
    let port = string(&mut env, &port);
    let bytes = env.convert_byte_array(&data).unwrap_or_default();
    let (a, b) = ((offset.max(0) as usize).min(bytes.len()), ((offset + count).max(0) as usize).min(bytes.len()));
    with(|s| {
        let mut msgs = Vec::new();
        s.parsers.entry(port.clone()).or_default().feed(&bytes[a..b], |m| msgs.push(m));
        if !msgs.is_empty() && !s.heard.contains(&port) {
            log::info!("midi: first message from {port}: {:02x?} ({} bindings loaded)", msgs[0], s.app.model.midi.bindings.len());
            s.heard.push(port.clone());
        }
        for m in msgs {
            s.app.midi(&port, m);
        }
    });
}

/// Lists and labels from the Java side. kind: "sources" (lines of "label\ttarget"), "midi" (lines of names),
/// "target" (the open source), "status" (a message for the user), "source" (a description of the open source).
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_info<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, kind: JString<'l>, value: JString<'l>) {
    let (kind, value) = (string(&mut env, &kind), string(&mut env, &value));
    with(|s| {
        let m = &mut s.app.model;
        match kind.as_str() {
            "sources" => {
                m.devices = value.lines().filter_map(|l| l.split_once('\t')).map(|(label, target)| Source { label: label.into(), target: target.into(), modes: vec![] }).collect();
            }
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
pub extern "system" fn Java_org_bummybend_app_Native_bindings<'l>(env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    let text = with(|s| serde_json::to_string_pretty(&s.app.model.midi.to_json()).unwrap_or_default()).unwrap_or_default();
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// The saved input from the last run ("" if none).
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_savedTarget<'l>(env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    let t = with(|s| s.app.model.target.clone()).unwrap_or_default();
    env.new_string(t).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Every reference patch through this phone's GPU. Returns the summary line.
#[no_mangle]
pub extern "system" fn Java_org_bummybend_app_Native_selftest<'l>(env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    let text = match bummycore::selftest::run_headless(None) {
        Ok(r) => format!("{}{}", if r.ok() { "PASS " } else { "FAIL " }, r.summary()),
        Err(e) => format!("FAIL no usable GPU: {e}"),
    };
    log::info!("selftest: {text}");
    env.new_string(text).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
