//! The app every platform shares: the patch, the engine, the controls, MIDI, scenes and saved state.
//! A shell (desktop window, Android activity, iOS view) owns the screens and the inputs, and calls in here.
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui_wgpu::wgpu;

use crate::engine::Engine;
use crate::meta::META;
use crate::pyrandom::PyRandom;
use crate::ui::{self, Action, Model};

/// Settings that belong to this machine, not to a look: never saved in or loaded from a scene.
#[derive(serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
struct Saved {
    patch: Option<crate::patch::Patch>,
    target: String,
    src2: String,
    capmode: String,
    audio_in: String,
    zoom: Option<f32>,
    out_screen: Option<i64>,
    ui_screen: Option<i64>,
    midi_in: String,
}

/// Effects a phone can't run yet (hidden from its controls): the sound and second-source effects.
pub fn phone_hidden() -> HashSet<String> {
    // the compressed-video effects run in the core itself (the phone apps are built with its H.264 stage)
    let here = |id: &String| id == "jpeg" || id == "h264drop" || id == "h264rep";
    ["CPU_STAGE", "NEEDS_AUDIO", "NEEDS_SRC2"].iter().flat_map(|s| META.set(s).iter().cloned()).filter(|id| !here(id)).collect()
}

/// A stage that sits between the source and the engine on its own thread: frames go in, changed frames come
/// out when they are ready (the newest frame wins on both sides).
pub trait FrameStage: Send {
    fn push(&self, frame: Vec<u8>);
    fn latest(&self) -> Option<Vec<u8>>;
}

pub struct App {
    pub model: Model,
    pub engine: Engine,
    pub ctx: egui::Context,
    renderer: egui_wgpu::Renderer,
    pub frame: u64,
    pub data_dir: PathBuf,
    preview_version: u64,
    events: Vec<egui::Event>,
    start: Instant,
    new_frame: Option<Vec<u8>>,
    new_frame2: Option<Vec<u8>>,
    /// JPEG BYTE CORRUPTION, running while its effect is on (and the frame format it was started for)
    jpeg: Option<(crate::jpeg::Stage, (u32, u32, bool))>,
    /// The platform's H.264 stage, set by the shell while those effects are on. It comes after the JPEG stage.
    pub h264: Option<Box<dyn FrameStage>>,
    /// The built-in H.264 stage (where the app is built with one), and the format and keyframe gap it was started for
    #[cfg(feature = "h264")]
    h264_own: Option<(crate::h264::Stage, (u32, u32, bool, i64))>,
    saved_json: String,
    last_save: Instant,
    fps_t: Instant,
    fps_n: u32,
    in_n: u32,
    last_draw: Option<Instant>,
    sec_late: u32,
    sec_worst: f32,
    /// the remembered screens from the last run: Some(None) = a window, None = never chosen
    pub wanted_out_screen: Option<Option<usize>>,
    pub wanted_ui_screen: Option<Option<usize>>,
    target_fps: f32,
    /// sound level 0..1 for AUDIO MOVES KNOBS (None = no sound input)
    pub loudness: Option<f32>,
    // ---- overload protection: never queue more GPU work than the GPU has finished
    gpu_in_flight: Arc<AtomicU32>,
    gpu_last_ms: Arc<AtomicU32>,
    gpu_last_done: Arc<Mutex<Instant>>,
    overloaded_since: Option<Instant>,
    gpu_error: Arc<Mutex<Option<String>>>,
    /// wakes the thread that waits on the GPU, so a finished frame is noticed (and timed) the moment it is done
    gpu_watch: std::sync::mpsc::Sender<()>,
}

/// A frame slower than this for `OVERLOAD_SECONDS` on a phone or tablet lowers the bend resolution one step:
/// a GPU kept this far behind starves the system's own drawing, and some phone drivers do not survive it.
const OVERLOAD_MS: f32 = 70.0;
const OVERLOAD_SECONDS: f32 = 2.0;
/// Bent frames the GPU may be working on at once. One would be enough to stop work piling up, but some
/// graphics systems report "finished" several milliseconds late, and waiting on that report would cost frames.
const MAX_IN_FLIGHT: u32 = 2;

impl App {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, ui_format: wgpu::TextureFormat, data_dir: PathBuf) -> Self {
        let ctx = egui::Context::default();
        ui::style(&ctx);
        let renderer = egui_wgpu::Renderer::new(&device, ui_format, egui_wgpu::RendererOptions::default());
        let mut model = Model::default();
        let saved: Saved = std::fs::read_to_string(data_dir.join("app.json")).ok()
            .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if let Some(mut p) = saved.patch {
            // keep knobs added since the state was saved
            for (k, v) in crate::patch::Patch::default().k {
                p.k.entry(k).or_insert(v);
            }
            if !META.resolutions.contains(&p.res) {
                p.res = "1920x1080".into();
            }
            if META.codecs.iter().all(|c| c.id != p.enc) {
                p.enc = "ulaw".into();
            }
            p.freeze = false;
            model.patch = p;
        }
        model.target = saved.target;
        model.src2 = saved.src2;
        model.capmode = saved.capmode;
        model.audio_in = saved.audio_in;
        model.zoom = saved.zoom.unwrap_or(1.0).clamp(0.5, 2.5);
        model.midi.only = saved.midi_in;
        let screen = |v: Option<i64>| v.map(|i| (i >= 0).then_some(i as usize));
        let (wanted_out_screen, wanted_ui_screen) = (screen(saved.out_screen), screen(saved.ui_screen));
        let _ = model.midi.load(&data_dir.join("midi.json"));
        model.midi.changed = false;
        // a GPU error (out of memory, a driver refusing a shader) must never take the app down mid-show
        let gpu_error = Arc::new(Mutex::new(None));
        let ge = gpu_error.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            log::error!("GPU error: {e}");
            *ge.lock().unwrap_or_else(|p| p.into_inner()) = Some(e.to_string());
        }));
        let (gpu_watch, submitted) = std::sync::mpsc::channel::<()>();
        let watch_device = device.clone();
        std::thread::Builder::new().name("bummybend-gpu".into()).spawn(move || {
            // finished-work callbacks only run inside poll(): wait here, off the render thread
            while submitted.recv().is_ok() {
                while submitted.try_recv().is_ok() {}
                let _ = watch_device.poll(wgpu::PollType::wait_indefinitely());
            }
        }).expect("gpu watcher thread");
        let mut engine = Engine::new(device, queue);
        let (w, h) = model.patch.size();
        engine.configure(w, h);
        let now = Instant::now();
        let mut app = App {
            model, engine, ctx, renderer, frame: 0, data_dir, preview_version: 0, events: Vec::new(), start: now,
            new_frame: None, new_frame2: None, jpeg: None, h264: None,
            #[cfg(feature = "h264")]
            h264_own: None,
            saved_json: String::new(), last_save: now, fps_t: now, fps_n: 0, in_n: 0,
            last_draw: None, sec_late: 0, sec_worst: 0.0, wanted_out_screen, wanted_ui_screen, target_fps: 60.0, loudness: None,
            gpu_in_flight: Arc::new(AtomicU32::new(0)), gpu_last_ms: Arc::new(AtomicU32::new(0)), gpu_last_done: Arc::new(Mutex::new(now)),
            overloaded_since: None, gpu_error, gpu_watch,
        };
        app.kill(); // every effect starts at 0; faders latched until brought up from zero
        app.model.scenes = app.scene_list();
        app
    }

    // ---- input from the shell -------------------------------------------------

    /// The bend resolution and byte format sources must deliver.
    pub fn frame_format(&self) -> (u32, u32, bool) {
        let (w, h) = self.model.patch.size();
        (w, h, self.model.patch.yuv)
    }

    /// A new input frame at the bend resolution: RGBA (w*h*4 bytes), or packed YUYV (w*h*2) in YUV mode.
    /// It passes through the compressed-video stages that are on (JPEG first, then H.264) before the engine sees it.
    pub fn push_frame(&mut self, frame: Vec<u8>) {
        self.in_n += 1;
        if self.model.patch.freeze {
            return;
        }
        let p = &self.model.patch;
        let mut frame = Some(frame);
        if p.on("jpeg") && !self.model.hidden.contains("jpeg") {
            let format = self.frame_format();
            if self.jpeg.as_ref().is_none_or(|(_, f)| *f != format) {
                self.jpeg = Some((crate::jpeg::Stage::start(format.0, format.1, format.2), format));
            }
            let stage = &self.jpeg.as_ref().unwrap().0;
            stage.set(p.g("jpeg"), crate::jpeg::quality(p.g("jpeg_x")));
            stage.push(frame.take().unwrap());
            frame = stage.latest();
        } else {
            self.jpeg = None;
        }
        #[cfg(feature = "h264")]
        if crate::mosh::on(p) && !self.model.hidden.contains("h264drop") {
            let (w, h, yuv) = self.frame_format();
            // the keyframe gap is fixed when an encoder starts, so it restarts when that knob moves
            let key = (w, h, yuv, crate::mosh::gap(p.g("h264drop_x")));
            if self.h264_own.as_ref().is_none_or(|(_, k)| *k != key) {
                self.h264_own = Some((crate::h264::Stage::start(w, h, yuv, key.3), key));
            }
            let stage = &self.h264_own.as_ref().unwrap().0;
            stage.set(crate::mosh::Knobs::of(p));
            if let Some(f) = frame.take() {
                stage.push(f);
            }
            frame = stage.latest();
        } else {
            self.h264_own = None;
        }
        if let Some(stage) = &self.h264 {
            if let Some(f) = frame.take() {
                stage.push(f);
            }
            frame = stage.latest();
        }
        if let Some(f) = frame {
            self.new_frame = Some(f);
        }
    }
    pub fn push_frame2(&mut self, frame: Vec<u8>) {
        self.new_frame2 = Some(frame);
    }
    pub fn midi(&mut self, port: &str, msg: [u8; 3]) {
        self.model.midi.push(port, msg);
    }
    pub fn set_audio(&mut self, samples: &[f32]) {
        self.engine.set_audio(samples);
    }

    /// Pointer / touch positions are in physical pixels of the controls surface.
    fn pt(&self, x: f32, y: f32) -> egui::Pos2 {
        let ppp = self.ctx.pixels_per_point();
        egui::pos2(x / ppp, y / ppp)
    }
    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.events.push(egui::Event::PointerMoved(p));
    }
    pub fn pointer_button(&mut self, x: f32, y: f32, secondary: bool, pressed: bool) {
        let pos = self.pt(x, y);
        let button = if secondary { egui::PointerButton::Secondary } else { egui::PointerButton::Primary };
        self.events.push(egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() });
    }
    pub fn pointer_gone(&mut self) {
        self.events.push(egui::Event::PointerGone);
    }
    pub fn scroll(&mut self, dx: f32, dy: f32) {
        let ppp = self.ctx.pixels_per_point();
        self.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(dx / ppp, dy / ppp),
                                                   phase: egui::TouchPhase::Move, modifiers: Default::default(),
                                                   source: egui::MouseWheelSource::Unknown });
    }
    /// One finger: phase 0 = down, 1 = move, 2 = up, 3 = cancelled. The first finger also drives the pointer.
    pub fn touch(&mut self, id: u64, phase: u32, x: f32, y: f32, primary: bool) {
        let pos = self.pt(x, y);
        let ph = [egui::TouchPhase::Start, egui::TouchPhase::Move, egui::TouchPhase::End, egui::TouchPhase::Cancel][phase.min(3) as usize];
        self.events.push(egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase: ph, pos, force: None });
        if primary {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            match phase {
                0 => self.events.extend([egui::Event::PointerMoved(pos), button(true)]),
                1 => self.events.push(egui::Event::PointerMoved(pos)),
                _ => self.events.extend([button(false), egui::Event::PointerGone]),
            }
        }
    }

    // ---- commands ---------------------------------------------------------------

    pub fn kill(&mut self) {
        self.model.patch.kill();
        // Faders/knobs on effect amounts stay latched until brought back to zero.
        let targets: HashSet<String> = META.effects.iter().flat_map(|e| [format!("P:{}", e.id), format!("T:{}", e.id)]).collect();
        self.model.midi.latch(&targets);
    }

    /// Turn on a few effects at random strengths: a starting point to play from.
    pub fn randomize(&mut self) {
        let mut r = PyRandom::new(self.start.elapsed().as_nanos() as u64 ^ self.frame);
        self.model.patch.kill();
        let skip = |id: &String| ["CPU_STAGE", "NEEDS_SRC2", "NEEDS_AUDIO"].iter().any(|s| META.set(s).contains(id)) || self.model.hidden.contains(id);
        let mut pool: Vec<&String> = META.effects.iter().map(|e| &e.id).filter(|id| !skip(id)).collect();
        let n = 2 + (r.random() * 3.0) as usize;
        for _ in 0..n.min(pool.len()) {
            let id = pool.swap_remove((r.random() * pool.len() as f64) as usize).clone();
            self.model.patch.set(&id, ((0.25 + 0.75 * r.random()) * 100.0).round() / 100.0);
            self.model.patch.set(&format!("{id}_x"), (r.random() * 100.0).round() / 100.0);
        }
    }

    /// "kill", "random", "snap", "fullscreen", "scene_next", "scene_prev", "scene_save[:name]", "scene_load:name", "scene_delete:name"
    pub fn command(&mut self, cmd: &str) {
        let (name, arg) = cmd.split_once(':').map_or((cmd, None), |(n, a)| (n, Some(a)));
        match name {
            "kill" => self.kill(),
            "random" => self.randomize(),
            "snap" => self.model.actions.push(Action::Snapshot),
            "fullscreen" => self.model.actions.push(Action::ToggleFullscreen),
            "scene_next" | "scene_prev" => {
                let names = self.scene_list();
                if !names.is_empty() {
                    let n = names.len() as i64;
                    let cur = names.iter().position(|s| *s == self.model.scene).map_or(-1, |i| i as i64);
                    let i = (cur + if name == "scene_next" { 1 } else { -1 }).rem_euclid(n);
                    self.load_scene(&names[i as usize].clone());
                }
            }
            "scene_save" => self.save_scene(arg),
            "scene_load" => self.load_scene(arg.unwrap_or("")),
            "scene_delete" => {
                if let Some(a) = arg {
                    let _ = std::fs::remove_file(self.scene_path(a));
                    if self.model.scene == a {
                        self.model.scene.clear();
                    }
                    self.model.scenes = self.scene_list();
                }
            }
            _ => {}
        }
    }

    // ---- scenes: the knob patch + the MIDI bindings -------------------------------

    fn scene_path(&self, name: &str) -> PathBuf {
        let safe: String = name.chars().filter(|c| c.is_alphanumeric() || "-_ .".contains(*c)).collect();
        self.data_dir.join("scenes").join(format!("{safe}.json"))
    }
    pub fn scene_list(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.data_dir.join("scenes")).into_iter().flatten().flatten()
            .filter_map(|e| e.path().file_stem().filter(|_| e.path().extension().is_some_and(|x| x == "json")).map(|s| s.to_string_lossy().to_string()))
            .collect();
        v.sort();
        v
    }
    pub fn save_scene(&mut self, name: Option<&str>) {
        let name = name.map(str::to_string).unwrap_or_else(|| {
            let have = self.scene_list();
            (1..1000).map(|n| format!("scene-{n:02}")).find(|n| !have.contains(n)).unwrap_or("scene".into())
        });
        let path = self.scene_path(&name);
        let data = serde_json::json!({"bummybend": "scene", "version": 2, "patch": self.model.patch, "midi": self.model.midi.to_json()["bindings"]});
        let res = std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(&data).unwrap()));
        self.model.status = match res { Ok(()) => format!("saved scene {name}"), Err(e) => format!("could not save {name}: {e}") };
        self.model.scene = name;
        self.model.scenes = self.scene_list();
    }
    pub fn load_scene(&mut self, name: &str) {
        let data: Option<serde_json::Value> = std::fs::read_to_string(self.scene_path(name)).ok().and_then(|t| serde_json::from_str(&t).ok());
        let Some(data) = data else {
            self.model.status = format!("could not load {name}");
            return;
        };
        let p = &mut self.model.patch;
        let (old_res, old_yuv) = (p.res.clone(), p.yuv);
        if let Ok(scene) = serde_json::from_value::<crate::patch::Patch>(data["patch"].clone()) {
            // a Rust scene: everything but the bend resolution and the frozen state
            for (k, v) in scene.k {
                if p.k.contains_key(&k) {
                    p.k.insert(k, v);
                }
            }
            (p.enc, p.enc_out, p.channels, p.yuv, p.drift, p.pixel) = (scene.enc, scene.enc_out, scene.channels, scene.yuv, scene.drift, scene.pixel);
        } else {
            let mut patch = data["patch"].clone(); // a scene from the Python app
            if let Some(o) = patch.as_object_mut() {
                o.remove("res");
            }
            p.apply(&patch);
        }
        if data.get("midi").is_some() {
            self.model.midi.from_json(&data["midi"]);
        }
        if (p.res != old_res) || (p.yuv != old_yuv) {
            self.model.actions.push(Action::Restart);
        }
        self.model.scene = name.to_string();
        self.model.status = format!("scene {name}");
    }

    fn save_state(&mut self) {
        let m = &self.model;
        let screen = |v: Option<usize>| Some(v.map_or(-1, |i| i as i64));
        let s = Saved { patch: Some(m.patch.clone()), target: m.target.clone(), src2: m.src2.clone(), capmode: m.capmode.clone(),
                        audio_in: m.audio_in.clone(), zoom: Some(m.zoom), out_screen: screen(m.out_screen),
                        ui_screen: screen(m.ui_screen), midi_in: m.midi.only.clone() };
        let json = serde_json::to_string_pretty(&s).unwrap_or_default();
        if json != self.saved_json {
            let _ = std::fs::create_dir_all(&self.data_dir);
            let _ = std::fs::write(self.data_dir.join("app.json"), &json);
            self.saved_json = json;
        }
    }
    /// Call when the app is closing or going to the background.
    pub fn flush(&mut self) {
        self.save_state();
        if self.model.midi.changed {
            let _ = self.model.midi.save(&self.data_dir.join("midi.json"));
            self.model.midi.changed = false;
        }
    }

    // ---- one frame ----------------------------------------------------------------

    /// Run MIDI and the bend pipeline, and composite the output picture at `out_w` x `out_h`. The GPU work is
    /// submitted here, on its own, so its real duration can be measured (drawing to a screen waits for the
    /// display's refresh, which would hide it).
    pub fn bend(&mut self, out_w: u32, out_h: u32) {
        let now = Instant::now();
        if self.last_draw.is_none() {
            self.fps_t = now; // the first second of statistics starts with the first frame, not with app start-up
        }
        if let Some(last) = self.last_draw {
            let dt = (now - last).as_secs_f32() * 1000.0;
            self.sec_worst = self.sec_worst.max(dt);
            if dt > 1500.0 / self.target_fps {
                self.sec_late += 1;
            }
        }
        self.last_draw = Some(now);
        for cmd in self.model.midi.process(&mut self.model.patch) {
            self.command(&cmd);
        }
        self.model.midi.update_lights(&self.model.patch);

        // ---- overload protection
        let _ = self.engine.device.poll(wgpu::PollType::Poll); // lets finished-work callbacks run
        let gpu_error = self.gpu_error.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(e) = gpu_error {
            // whatever was just switched on is more than this GPU can do: everything off, and say why
            self.kill();
            self.model.status = format!("GPU error, all effects switched off: {}", e.lines().next().unwrap_or(""));
        }
        let ms = f32::from_bits(self.gpu_last_ms.load(Ordering::Relaxed));
        if ms > 0.0 {
            let s = &mut self.model.stats;
            s.gpu_ms = if s.gpu_ms == 0.0 { ms } else { s.gpu_ms + (ms - s.gpu_ms) * 0.2 };
        }
        if self.gpu_in_flight.load(Ordering::Relaxed) >= MAX_IN_FLIGHT {
            // The GPU is still behind on earlier frames: do not pile another one on top. The output keeps its
            // last picture and the controls stay responsive; the frame rate shows the real pace.
            return;
        }
        if self.model.single_window && self.model.stats.gpu_ms > OVERLOAD_MS {
            let since = *self.overloaded_since.get_or_insert(now);
            if (now - since).as_secs_f32() > OVERLOAD_SECONDS {
                self.overloaded_since = None;
                let res = &META.resolutions;
                if let Some(next) = res.iter().position(|r| *r == self.model.patch.res).and_then(|i| res.get(i + 1)) {
                    self.model.status = format!("GPU overloaded ({:.0} ms a frame): bend resolution lowered to {next}. Raise it again under BEND RES when the patch is lighter.", self.model.stats.gpu_ms);
                    self.model.patch.res = next.clone();
                    self.model.stats.gpu_ms = 0.0;
                    self.gpu_last_ms.store(0, Ordering::Relaxed);
                    self.model.actions.push(Action::Restart);
                }
            }
        } else {
            self.overloaded_since = None;
        }

        let (w, h) = self.model.patch.size();
        if (w, h) != (self.engine.w, self.engine.h) {
            self.engine.configure(w, h);
            self.new_frame = None;
            self.new_frame2 = None;
        }
        let want = (w * h * if self.model.patch.yuv { 2 } else { 4 }) as usize;
        if let Some(f) = self.new_frame.take() {
            if f.len() == want {
                self.engine.upload(&f);
            }
        }
        if let Some(f) = self.new_frame2.take() {
            if f.len() == want {
                self.engine.upload2(&f);
            }
        }
        self.frame += 1;
        // AUDIO MOVES KNOBS: every effect that is on follows the sound level
        let d = self.model.patch.g("audmod");
        let patch = match self.loudness {
            Some(lvl) if d > 0.0 => {
                let mut q = self.model.patch.clone();
                for e in &META.effects {
                    if e.id != "audmod" && e.id != "trails" && q.on(&e.id) {
                        let v = q.g(&e.id) * (1.0 - d + d * lvl as f64 * 1.6);
                        q.set(&e.id, v.clamp(0.0, 1.0));
                    }
                }
                std::borrow::Cow::Owned(q)
            }
            _ => std::borrow::Cow::Borrowed(&self.model.patch),
        };
        let mut enc = self.engine.device.create_command_encoder(&Default::default());
        self.engine.run(&mut enc, &patch, self.frame);
        let (ow, oh) = if out_w == 0 || out_h == 0 { (w, h) } else { (out_w, out_h) };
        self.engine.composite(&mut enc, ow, oh, &patch);
        self.model.aspect = ow as f32 / oh as f32;
        // submit, and hold back the next bent frame until the GPU reports this one done
        let queued_behind = self.gpu_in_flight.fetch_add(1, Ordering::Relaxed);
        let (in_flight, last, last_done, t0) = (self.gpu_in_flight.clone(), self.gpu_last_ms.clone(), self.gpu_last_done.clone(), Instant::now());
        self.engine.queue.submit([enc.finish()]);
        self.engine.queue.on_submitted_work_done(move || {
            // a frame that started on an idle GPU took (now - submit); one queued behind another took the
            // time since that one finished
            let mut done = last_done.lock().unwrap_or_else(|p| p.into_inner());
            let took = if queued_behind == 0 { t0.elapsed() } else { done.elapsed() };
            *done = Instant::now();
            last.store((took.as_secs_f32() * 1000.0).max(0.01).to_bits(), Ordering::Relaxed);
            in_flight.fetch_sub(1, Ordering::Relaxed);
        });
        let _ = self.gpu_watch.send(());

        self.fps_n += 1;
        let dt = self.fps_t.elapsed().as_secs_f32();
        if dt >= 1.0 {
            let s = &mut self.model.stats;
            s.out_fps = self.fps_n as f32 / dt;
            s.in_fps = self.in_n as f32 / dt;
            s.late = self.sec_late;
            s.worst_ms = self.sec_worst;
            s.total_late += self.sec_late as u64;
            s.total_frames += self.fps_n as u64;
            (self.fps_n, self.in_n, self.sec_late, self.sec_worst, self.fps_t) = (0, 0, 0, 0.0, Instant::now());
        }
        if self.last_save.elapsed().as_secs_f32() > 2.0 {
            self.last_save = Instant::now();
            self.flush();
        }
    }

    /// Draw the output picture to a screen (HDMI out, the OUTPUT window).
    pub fn draw_output(&mut self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, format: wgpu::TextureFormat) {
        self.engine.blit(enc, view, format);
    }

    /// Lay out and draw the controls on a surface of `size` physical pixels. Returns extra command buffers to
    /// submit before `enc`.
    pub fn draw_controls(&mut self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, size: [u32; 2], native_scale: f32) -> Vec<wgpu::CommandBuffer> {
        if self.preview_version != self.engine.out_version {
            if let Some(id) = self.model.preview.take() {
                self.renderer.free_texture(&id);
            }
            if let Some(v) = self.engine.out_view() {
                self.model.preview = Some(self.renderer.register_native_texture(&self.engine.device, v, wgpu::FilterMode::Linear));
            }
            self.preview_version = self.engine.out_version;
        }
        self.ctx.set_zoom_factor(self.model.zoom);
        let ppp = native_scale * self.model.zoom;
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32 / ppp, size[1] as f32 / ppp))),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(native_scale);
        let model = &mut self.model;
        let out = self.ctx.run_ui(raw, |ui| ui::draw(ui, model));
        for cmd in std::mem::take(&mut self.model.commands) {
            self.command(&cmd);
        }
        let jobs = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let (device, queue) = (&self.engine.device, &self.engine.queue);
        for (id, delta) in &out.textures_delta.set {
            for d in delta {
                self.renderer.update_texture(device, queue, *id, d);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: size, pixels_per_point: out.pixels_per_point };
        let extra = self.renderer.update_buffers(device, queue, enc, &jobs, &screen);
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("controls"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.004, g: 0.004, b: 0.005, a: 1.0 }), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            }).forget_lifetime();
            self.renderer.render(&mut rp, &jobs, &screen);
        }
        for id in &out.textures_delta.free {
            self.renderer.free_texture(id);
        }
        extra
    }

    /// What the shell must do now (open a source, go fullscreen, ...).
    pub fn take_actions(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.model.actions)
    }
    /// Input frames that arrived but were replaced by a newer one before they could be bent.
    pub fn count_input(&mut self, extra: u32) {
        self.in_n += extra;
    }
    pub fn count_skipped(&mut self, n: u32) {
        self.model.stats.skipped = n;
        self.model.stats.total_skipped += n as u64;
    }
}
