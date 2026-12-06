//! The controls: one layout for every screen, from a phone held upright to a desktop window.
//! Pure egui over a `Model`; no GPU or platform code here, so the layout is tested headless (tests/ui.rs).
use std::collections::HashSet;

use egui::{vec2, Align2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, Ui, Vec2};

use crate::meta::{Effect, META};
use crate::midi::{control_label, Midi, ACTIONS};
use crate::patch::Patch;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub label: String,
    pub target: String,
    /// capture modes this device offers, e.g. "mjpeg 1280x720@60" (may be empty)
    pub modes: Vec<String>,
}

/// Things only the shell (desktop window, Android activity, iOS view) can do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    OpenSource { second: bool, target: String },
    PickVideo { second: bool },
    Rescan,
    CapMode(String),
    /// put the OUTPUT (or the CONTROLS) fullscreen on a screen, or back in a window (None)
    Screen { controls: bool, monitor: Option<usize> },
    ToggleFullscreen,
    Snapshot,
    AudioIn(String),
    /// bend resolution or byte format changed: sources must restart
    Restart,
    ExportBindings,
    ImportBindings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Popup {
    #[default]
    None,
    Input,
    Screens,
    Midi,
    Scenes,
    Learn,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub out_fps: f32,
    pub in_fps: f32,
    pub skipped: u32,
    pub late: u32,
    pub worst_ms: f32,
    pub total_skipped: u64,
    pub total_late: u64,
    pub total_frames: u64,
    pub source: String,
    pub errors: Vec<String>,
    pub gpu: String,
    /// measured GPU time of one bent frame, in ms (0 until the first one finishes)
    pub gpu_ms: f32,
}

/// A control's place on screen, recorded for the layout tests.
#[derive(Clone, Debug)]
pub struct Placed {
    pub kind: &'static str,
    pub name: String,
    pub rect: Rect,
    /// the area it must stay inside (its scroll view or the screen)
    pub clip: Rect,
}

pub struct Model {
    pub patch: Patch,
    pub midi: Midi,
    pub devices: Vec<Source>,
    pub files: Vec<Source>,
    pub audio_inputs: Vec<(String, String)>,
    pub monitors: Vec<String>,
    pub midi_ports: Vec<String>,
    pub target: String,
    pub src2: String,
    pub capmode: String,
    pub audio_in: String,
    /// which screen each window is fullscreen on (None = a window)
    pub out_screen: Option<usize>,
    pub ui_screen: Option<usize>,
    pub builtin_screen: usize,
    /// one window on this platform (phones): no SCREENS menu for the controls
    pub single_window: bool,
    pub stats: Stats,
    pub status: String,
    pub tab: usize,
    pub zoom: f32,
    pub scene: String,
    pub scenes: Vec<String>,
    pub popup: Popup,
    pub input_second: bool,
    pub show_settings: bool,
    /// MIDI learn mode (touch screens, where there is no right-click): a tap picks the control to bind
    /// instead of working it, until the mode is switched off
    pub learn_mode: bool,
    pub actions: Vec<Action>,
    /// names for `App::action` ("kill", "random", "scene_next", ...), run after the UI pass
    pub commands: Vec<String>,
    pub preview: Option<egui::TextureId>,
    pub aspect: f32,
    /// effects this platform can't run yet (hidden from the UI)
    pub hidden: HashSet<String>,
    pub record: bool,
    pub placed: Vec<Placed>,
}

impl Default for Model {
    fn default() -> Self {
        Model {
            patch: Patch::default(), midi: Midi::default(), devices: vec![], files: vec![], audio_inputs: vec![], monitors: vec![],
            midi_ports: vec![], target: String::new(), src2: String::new(), capmode: String::new(), audio_in: String::new(),
            out_screen: None, ui_screen: None, builtin_screen: 0, single_window: false, stats: Stats::default(),
            status: String::new(), tab: 0, zoom: 1.0, scene: String::new(), scenes: vec![], popup: Popup::None,
            input_second: false, show_settings: false, learn_mode: false, actions: vec![], commands: vec![], preview: None, aspect: 16.0 / 9.0,
            hidden: HashSet::new(), record: false, placed: vec![],
        }
    }
}

const OFF: Color32 = Color32::from_rgb(38, 38, 46);
const PINK: Color32 = Color32::from_rgb(255, 77, 179);
const TEAL: Color32 = Color32::from_rgb(64, 191, 166);
const LATCHED: Color32 = Color32::from_rgb(255, 170, 60);
const DIM: Color32 = Color32::from_rgb(150, 150, 160);
/// smallest side of anything meant to be touched, in points
pub const TOUCH: f32 = 40.0;

fn rgb(c: [f32; 3]) -> Color32 {
    Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8)
}

pub fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.visuals.panel_fill = Color32::from_rgb(15, 15, 18);
        s.visuals.window_fill = Color32::from_rgb(22, 22, 27);
        s.visuals.extreme_bg_color = Color32::from_rgb(30, 30, 37);
        s.spacing.item_spacing = vec2(6.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.spacing.interact_size = vec2(TOUCH, 26.0);
        s.spacing.scroll.bar_width = 6.0;
        s.override_font_id = Some(FontId::monospace(13.0));
    });
}

impl Model {
    /// Switch MIDI learn mode on or off; either way nothing is left half-learned.
    pub fn set_learn_mode(&mut self, on: bool) {
        self.learn_mode = on;
        self.midi.learning = None;
        self.midi.learned = None;
        if self.popup == Popup::Learn {
            self.popup = Popup::None;
        }
    }

    fn rec(&mut self, ui: &Ui, kind: &'static str, name: &str, rect: Rect) {
        if self.record {
            self.placed.push(Placed { kind, name: name.to_string(), rect, clip: ui.clip_rect() });
        }
    }

    pub fn source_label(&self, target: &str) -> String {
        if target.is_empty() {
            return "(none)".into();
        }
        self.devices.iter().chain(&self.files).find(|s| s.target == target).map(|s| s.label.clone())
            .unwrap_or_else(|| target.rsplit(['/', '\\']).next().unwrap_or(target).to_string())
    }

    pub fn effects_in(&self, group: &str) -> Vec<&'static Effect> {
        META.effects.iter().filter(|e| e.group == group && !self.hidden.contains(&e.id)).collect()
    }

    pub fn active(&self) -> Vec<&'static Effect> {
        META.effects.iter().filter(|e| self.patch.on(&e.id) && !self.hidden.contains(&e.id)).collect()
    }

    pub fn target_label(&self, target: &str) -> String {
        let Some((kind, name)) = target.split_once(':') else { return target.to_string() };
        if kind == "A" {
            return ACTIONS.iter().find(|(k, _)| *k == name).map(|(_, l)| l.to_string()).unwrap_or(name.to_string());
        }
        let base = name.strip_suffix("_x").or(name.strip_suffix("_y")).unwrap_or(name);
        if let Some(e) = META.effect(base) {
            let what = if name.ends_with("_x") { e.x.clone() } else if name.ends_with("_y") { e.y.clone().unwrap_or_default() }
                       else if kind == "T" { "ON / OFF".into() } else { "AMOUNT".into() };
            return format!("{}: {}", e.name, what);
        }
        name.to_uppercase()
    }
}

/// A flat button that is lit when `on`.
fn toggle(ui: &mut Ui, label: &str, on: bool, color: Color32, size: Vec2) -> Response {
    toggle_text(ui, label, on, color, size, Color32::from_rgb(205, 205, 215))
}

/// `off_text`: the label's colour while the button is not lit (tabs use their group's colour).
fn toggle_text(ui: &mut Ui, label: &str, on: bool, color: Color32, size: Vec2, off_text: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let mut fill = if on { color } else { OFF };
        if resp.hovered() {
            fill = fill.gamma_multiply(1.15);
        }
        if resp.is_pointer_button_down_on() {
            fill = fill.gamma_multiply(1.35);
        }
        ui.painter().rect_filled(rect, 5.0, fill);
        let text = if on { Color32::BLACK } else { off_text };
        let font = FontId::monospace(if size.x < 60.0 { 12.0 } else { 13.0 });
        let galley = ui.painter().layout(label.to_string(), font, text, size.x - 8.0);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, text);
    }
    resp
}

/// A knob: drag up / right to raise, down / left to lower. Returns the response; `value` is 0..1.
fn knob(ui: &mut Ui, label: &str, value: &mut f64, size: f32, color: Color32, percent: bool, latched: bool) -> Response {
    let font = FontId::monospace(11.0);
    let total = vec2(size.max(TOUCH) + 6.0, size + 34.0);
    let (rect, mut resp) = ui.allocate_exact_size(total, Sense::click_and_drag());
    if resp.dragged() {
        let d = resp.drag_delta();
        let nv = (*value + ((d.x - d.y) / 160.0) as f64).clamp(0.0, 1.0);
        if nv != *value {
            *value = (nv * 1000.0).round() / 1000.0;
            resp.mark_changed();
        }
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.text(rect.center_top(), Align2::CENTER_TOP, label, font.clone(), DIM);
        let c = rect.center_top() + vec2(0.0, 15.0 + size / 2.0);
        let r = size / 2.0;
        p.circle_filled(c, r, Color32::from_rgb(30, 30, 36));
        p.circle_filled(c, r * 0.68, Color32::from_rgb(60, 60, 70));
        let ang = |t: f32| (0.75 + 1.5 * t) * std::f32::consts::PI;
        let arc = |from: f32, to: f32, col: Color32| {
            let n = 24;
            let pts: Vec<egui::Pos2> = (0..=n).map(|i| {
                let a = ang(from + (to - from) * i as f32 / n as f32);
                c + vec2(a.cos(), a.sin()) * (r - 2.5)
            }).collect();
            p.add(egui::Shape::line(pts, Stroke::new(3.0, col)));
        };
        // latched (after KILL ALL / at startup): its MIDI control does nothing until it is brought to zero
        arc(0.0, 1.0, if latched { LATCHED } else { Color32::from_rgb(45, 45, 54) });
        let v = *value as f32;
        if v > 0.0 {
            arc(0.0, v, color);
        }
        let a = ang(v);
        p.circle_filled(c + vec2(a.cos(), a.sin()) * r * 0.48, 2.6, color);
        let txt = if latched { "TO 0".to_string() } else if percent { format!("{:.0}%", *value * 100.0) } else { format!("{:.0}", *value * 100.0) };
        p.text(rect.center_bottom(), Align2::CENTER_BOTTOM, txt, font, if latched { LATCHED } else { Color32::from_rgb(220, 220, 228) });
    }
    resp
}

/// Bind a MIDI control to this control: right-click or long-press it, or, in learn mode, just touch it (the
/// caller leaves the control's own action out while `m.learn_mode` is on). A dot marks a bound one.
fn learnable(ui: &Ui, m: &mut Model, resp: &Response, target: &str) {
    if m.learn_mode {
        if resp.clicked() || resp.drag_started() || resp.long_touched() {
            m.midi.learn(target);
        }
        if m.midi.learning.as_deref() == Some(target) || m.midi.learned.as_ref().is_some_and(|l| l.0 == target) {
            ui.painter().rect_stroke(resp.rect.expand(1.0), 5.0, Stroke::new(2.0, PINK), egui::StrokeKind::Outside);
        }
    } else if resp.secondary_clicked() || resp.long_touched() {
        m.midi.learn(target);
        m.popup = Popup::Learn;
    }
    if let Some(ctl) = m.midi.control_for(target) {
        let col = if m.midi.latched.contains(ctl) { LATCHED } else { PINK };
        // knobs: beside the dial, clear of the label; buttons: in the corner
        let at = if target.starts_with("P:") { resp.rect.right_top() + vec2(-5.0, 20.0) } else { resp.rect.right_top() + vec2(-7.0, 7.0) };
        ui.painter().circle_filled(at, 3.5, col);
    }
}

pub fn strip_width(e: &Effect) -> f32 {
    if e.y.is_some() { 212.0 } else { 152.0 }
}
pub const STRIP_H: f32 = 142.0;

fn strip(ui: &mut Ui, m: &mut Model, e: &'static Effect) {
    let color = rgb(META.groups.iter().find(|g| g.key == e.group).map(|g| g.color).unwrap_or([0.8; 3]));
    let w = strip_width(e);
    let (rect, _) = ui.allocate_exact_size(vec2(w, STRIP_H), Sense::hover());
    m.rec(ui, "strip", &e.id, rect);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let ui = &mut ui;
    ui.spacing_mut().item_spacing = vec2(4.0, 3.0);
    let (bar, _) = ui.allocate_exact_size(vec2(w, 3.0), Sense::hover());
    ui.painter().rect_filled(bar, 0.0, color);
    let on = m.patch.on(&e.id);
    let r = toggle(ui, &e.name, on, color, vec2(w, 42.0)).on_hover_text(format!("{}\n\nTap: off / full. Big knob: amount.\nRight-click or long-press anything: MIDI learn.", e.hint));
    m.rec(ui, "button", &e.id, r.rect);
    if r.clicked() && !m.learn_mode {
        m.patch.set(&e.id, if on { 0.0 } else { 1.0 });
    }
    learnable(ui, m, &r, &format!("T:{}", e.id));
    let kc = if on { color } else { Color32::from_rgb(115, 115, 128) };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let one = |ui: &mut Ui, m: &mut Model, key: String, label: &str, size: f32, pct: bool| {
            let mut v = m.patch.g(&key);
            let latched = m.midi.control_for(&format!("P:{key}")).is_some_and(|c| m.midi.latched.contains(c));
            let r = knob(ui, label, &mut v, size, kc, pct, latched);
            if r.changed() && !m.learn_mode {
                m.patch.set(&key, v);
            }
            m.rec(ui, "knob", &key, r.rect);
            learnable(ui, m, &r, &format!("P:{key}"));
        };
        one(ui, m, e.id.clone(), "AMOUNT", 50.0, true);
        one(ui, m, format!("{}_x", e.id), &short(&e.x), 42.0, false);
        if let Some(y) = &e.y {
            one(ui, m, format!("{}_y", e.id), &short(y), 42.0, false);
        }
    });
}

fn short(label: &str) -> String {
    if label.chars().count() > 9 { label.chars().take(8).collect::<String>() + "." } else { label.to_string() }
}

fn strips(ui: &mut Ui, m: &mut Model, list: &[&'static Effect]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
        for e in list {
            strip(ui, m, e);
        }
    });
}

fn combo(ui: &mut Ui, m: &mut Model, label: &str, current: &str, items: &[(String, String)], width: f32) -> Option<String> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.add_sized([92.0, 20.0], egui::Label::new(RichText::new(label).color(DIM)).truncate());
        let text = items.iter().find(|(v, _)| v == current).map(|(_, t)| t.clone())
            .unwrap_or(if current.is_empty() { "(none)".into() } else { current.to_string() });
        let r = egui::ComboBox::from_id_salt(label).width(width).selected_text(text).truncate().show_ui(ui, |ui| {
            for (v, t) in items {
                if ui.selectable_label(v == current, t).clicked() {
                    chosen = Some(v.clone());
                }
            }
        });
        m.rec(ui, "combo", label, r.response.rect);
    });
    chosen
}

fn preview(ui: &mut Ui, m: &mut Model, w: f32) {
    let size = vec2(w, w / m.aspect.max(0.2));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    m.rec(ui, "preview", "preview", rect);
    ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
    if let Some(tex) = m.preview {
        ui.painter().image(tex, rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }
}

fn header(ui: &mut Ui, m: &mut Model) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("B U M M Y B E N D").color(PINK));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = toggle(ui, "+", false, OFF, vec2(TOUCH, TOUCH)).on_hover_text("Zoom the controls in (for small screens)");
            m.rec(ui, "button", "zoom+", r.rect);
            if r.clicked() {
                m.zoom = (m.zoom + 0.1).min(2.5);
            }
            ui.label(format!("UI {:.0}%", m.zoom * 100.0));
            let r = toggle(ui, "-", false, OFF, vec2(TOUCH, TOUCH)).on_hover_text("Zoom the controls out");
            m.rec(ui, "button", "zoom-", r.rect);
            if r.clicked() {
                m.zoom = (m.zoom - 0.1).max(0.5);
            }
        });
    });
    let s = &m.stats;
    ui.label(format!("out {:3.0} fps  in {:3.0} fps  {}", s.out_fps, s.in_fps, s.source));
    let bad = s.skipped > 0 || s.late > 0;
    ui.colored_label(if bad { Color32::from_rgb(255, 102, 77) } else { Color32::from_rgb(128, 255, 128) },
                     format!("last second: {} skipped, {} late, slowest {:.0} ms", s.skipped, s.late, s.worst_ms));
    if s.gpu_ms > 0.0 {
        // measured, not estimated: how long the GPU really takes for one frame of the current patch
        let budget = 1000.0 / 60.0;
        let frac = s.gpu_ms / budget;
        let col = if frac < 0.75 { Color32::from_rgb(102, 230, 102) } else if frac < 1.0 { Color32::from_rgb(255, 204, 51) } else { Color32::from_rgb(255, 77, 64) };
        let text = if frac <= 1.0 { format!("GPU {:.1} of {budget:.1} ms", s.gpu_ms) } else { format!("GPU OVERLOADED: {:.0} ms a frame ({:.0} fps)", s.gpu_ms, 1000.0 / s.gpu_ms) };
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
        ui.painter().rect_filled(bar, 3.0, Color32::from_rgb(30, 30, 37));
        ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac.min(1.0), bar.height())), 3.0, col.gamma_multiply(0.55));
        ui.painter().text(bar.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, text, FontId::monospace(11.0), Color32::WHITE);
    }
    for e in &s.errors {
        ui.colored_label(Color32::from_rgb(255, 102, 77), e);
    }
}

fn sources_row(ui: &mut Ui, m: &mut Model, w: f32) {
    ui.horizontal(|ui| {
        ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("INPUT").color(DIM)));
        ui.add(egui::Label::new(RichText::new(m.source_label(&m.target)).color(Color32::from_rgb(153, 255, 230))).truncate());
    });
    if !m.single_window || !m.src2.is_empty() {
        ui.horizontal(|ui| {
            ui.add_sized([92.0, 18.0], egui::Label::new(RichText::new("2ND").color(DIM)));
            ui.add(egui::Label::new(m.source_label(&m.src2)).truncate());
        });
    }
    let r = toggle(ui, "SWAP INPUT", false, TEAL, vec2(w, TOUCH)).on_hover_text("Pick a capture card or a video, live. The output keeps running.");
    m.rec(ui, "button", "swap-input", r.rect);
    if r.clicked() {
        m.popup = Popup::Input;
        m.actions.push(Action::Rescan);
    }
}

fn settings(ui: &mut Ui, m: &mut Model, w: f32) {
    let cw = (w - 110.0).max(120.0);
    if !m.audio_inputs.is_empty() {
        let mut items = vec![(String::new(), "default input".to_string())];
        items.extend(m.audio_inputs.iter().map(|(l, n)| (n.clone(), l.clone())));
        let cur = m.audio_in.clone();
        if let Some(v) = combo(ui, m, "AUDIO IN", &cur, &items, cw) {
            m.audio_in = v.clone();
            m.actions.push(Action::AudioIn(v));
        }
    }
    let res: Vec<(String, String)> = META.resolutions.iter().map(|r| (r.clone(), r.clone())).collect();
    let cur = m.patch.res.clone();
    if let Some(v) = combo(ui, m, "BEND RES", &cur, &res, cw) {
        if v != m.patch.res {
            m.patch.res = v;
            m.actions.push(Action::Restart);
        }
    }
    let codecs: Vec<(String, String)> = META.codecs.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
    let cur = m.patch.enc.clone();
    if let Some(v) = combo(ui, m, "READ AS", &cur, &codecs, cw) {
        m.patch.enc = v;
    }
    let sb = META.sample_bytes(&m.patch.enc);
    let mut outs = vec![("same".to_string(), "same as read".to_string())];
    outs.extend(META.codecs.iter().filter(|c| c.bytes == sb).map(|c| (c.id.clone(), c.name.clone())));
    let cur = m.patch.enc_out.clone();
    if let Some(v) = combo(ui, m, "WRITE AS", &cur, &outs, cw) {
        m.patch.enc_out = v;
    }
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([92.0, 20.0], egui::Label::new(RichText::new("CHANNELS").color(DIM)));
        for c in 1..=3u32 {
            let tip = ["1 channel: the whole stream is one signal (colours bleed)", "2 channels: alternate samples are left / right",
                       "3 channels: every third sample, so R, G and B are bent separately"][c as usize - 1];
            let r = toggle(ui, &c.to_string(), m.patch.channels == c, Color32::from_rgb(230, 230, 242), vec2(TOUCH, TOUCH)).on_hover_text(tip);
            m.rec(ui, "button", &format!("channels{c}"), r.rect);
            if r.clicked() {
                m.patch.channels = c;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_sized([92.0, 20.0], egui::Label::new(RichText::new("BEND BYTES").color(DIM)));
        for (yuv, label) in [(false, "RGB"), (true, "YUV 4:2:2")] {
            let r = toggle(ui, label, m.patch.yuv == yuv, Color32::from_rgb(230, 230, 242), vec2(88.0, TOUCH))
                .on_hover_text("RGB: the R,G,B bytes of every pixel.\nYUV 4:2:2: the Y,U,Y,V bytes a capture card sends.");
            m.rec(ui, "button", label, r.rect);
            if r.clicked() && m.patch.yuv != yuv {
                m.patch.yuv = yuv;
                m.actions.push(Action::Restart);
            }
        }
    });
}

fn switches(ui: &mut Ui, m: &mut Model, w: f32) {
    let third = ((w - 12.0) / 3.0).floor();
    ui.horizontal(|ui| {
        let r = toggle(ui, "DRIFT", m.patch.drift, rgb([0.2, 0.85, 1.0]), vec2(third, TOUCH))
            .on_hover_text("On: the video is one endless stream, so effects move from frame to frame.");
        m.rec(ui, "button", "drift", r.rect);
        if r.clicked() && !m.learn_mode {
            m.patch.drift = !m.patch.drift;
        }
        learnable(ui, m, &r, "B:drift");
        let r = toggle(ui, "PIXEL", m.patch.pixel, rgb([1.0, 0.55, 0.1]), vec2(third, TOUCH)).on_hover_text("Chunky nearest-neighbour scaling instead of smooth.");
        m.rec(ui, "button", "pixel", r.rect);
        if r.clicked() && !m.learn_mode {
            m.patch.pixel = !m.patch.pixel;
        }
        learnable(ui, m, &r, "B:pixel");
        let r = toggle(ui, "FREEZE", m.patch.freeze, rgb([0.3, 0.7, 1.0]), vec2(third, TOUCH)).on_hover_text("Hold the input frame");
        m.rec(ui, "button", "freeze", r.rect);
        if r.clicked() && !m.learn_mode {
            m.patch.freeze = !m.patch.freeze;
        }
        learnable(ui, m, &r, "B:freeze");
    });
    ui.horizontal(|ui| {
        for (cmd, label) in [("random", "RANDOM"), ("kill", "KILL ALL"), ("snap", "SNAP")] {
            let r = toggle(ui, label, false, OFF, vec2(third, TOUCH));
            m.rec(ui, "button", cmd, r.rect);
            if r.clicked() && !m.learn_mode {
                m.commands.push(cmd.to_string());
            }
            learnable(ui, m, &r, &format!("A:{cmd}"));
        }
    });
    ui.horizontal(|ui| {
        let kw = 62.0;
        let bw = ((w - kw - 18.0) / 3.0).floor();
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                if !m.monitors.is_empty() {
                    let r = toggle(ui, "SCREENS", m.out_screen.is_some(), Color32::from_rgb(242, 242, 242), vec2(bw, TOUCH))
                        .on_hover_text("Pick which screen the output and the controls go fullscreen on.");
                    m.rec(ui, "button", "screens", r.rect);
                    if r.clicked() && !m.learn_mode {
                        m.popup = Popup::Screens;
                    }
                    learnable(ui, m, &r, "A:fullscreen");
                }
                let r = toggle(ui, "MIDI", false, OFF, vec2(bw, TOUCH)).on_hover_text("Bindings list, export / import.");
                m.rec(ui, "button", "midi", r.rect);
                if r.clicked() {
                    m.popup = Popup::Midi;
                }
                let r = toggle(ui, "SCENES", false, OFF, vec2(bw, TOUCH)).on_hover_text("Save and load every knob plus the MIDI bindings.");
                m.rec(ui, "button", "scenes", r.rect);
                if r.clicked() {
                    m.popup = Popup::Scenes;
                }
            });
            if !m.midi.latched.is_empty() {
                ui.colored_label(LATCHED, format!("{} MIDI controls latched (orange):\nturn each to zero to wake it", m.midi.latched.len()));
            } else if !m.midi_ports.is_empty() {
                ui.add(egui::Label::new(RichText::new(format!("MIDI: {}", m.midi_ports.join(", "))).color(PINK)).truncate());
            }
        });
        let mut v = m.patch.g("mix");
        let r = knob(ui, "MIX", &mut v, 46.0, Color32::from_rgb(242, 242, 242), true, false);
        if r.changed() && !m.learn_mode {
            m.patch.set("mix", v);
        }
        m.rec(ui, "knob", "mix", r.rect);
        learnable(ui, m, &r, "P:mix");
    });
    if m.single_window {
        let r = toggle(ui, if m.learn_mode { "MIDI LEARN: ON" } else { "MIDI LEARN" }, m.learn_mode, PINK, vec2(w, TOUCH))
            .on_hover_text("While this is on: tap any button or knob, then move a control on your controller to bind it. Repeat for the next one.");
        m.rec(ui, "button", "learn-mode", r.rect);
        if r.clicked() {
            m.set_learn_mode(!m.learn_mode);
        }
    }
    if !m.status.is_empty() {
        ui.add(egui::Label::new(RichText::new(&m.status).color(DIM)).wrap());
    }
}

/// Learn mode's bar, always in view while the mode is on: what is picked, what it got bound to, and the way out.
fn learn_bar(ui: &mut Ui, m: &mut Model, w: f32) {
    let picked = m.midi.learning.clone();
    let bound = picked.as_ref().and_then(|t| m.midi.control_for(t).cloned());
    let text = match (&picked, &m.midi.learned) {
        (Some(t), _) => format!("{}\nmove a control on your controller{}", m.target_label(t),
                                bound.as_deref().map(|c| format!(" (now {})", control_label(c))).unwrap_or_default()),
        (None, Some((t, c))) => format!("{} = {}\ntap the next one", m.target_label(t), control_label(c)),
        _ => "MIDI LEARN\ntap a button or knob".to_string(),
    };
    let bw = 76.0;
    let buttons = if bound.is_some() { 2.0 } else { 1.0 };
    egui::Frame::new().stroke(Stroke::new(1.5, PINK)).corner_radius(5.0).inner_margin(5.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tw = (w - 13.0 - buttons * (bw + 6.0)).max(60.0);
            ui.allocate_ui_with_layout(vec2(tw, TOUCH), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(tw);
                ui.add(egui::Label::new(RichText::new(text).color(PINK).font(FontId::monospace(11.0))).wrap());
            });
            if let (Some(t), true) = (&picked, bound.is_some()) {
                let r = toggle(ui, "UNBIND", false, OFF, vec2(bw, TOUCH));
                m.rec(ui, "button", "learn-unbind", r.rect);
                if r.clicked() {
                    m.midi.unbind(t);
                }
            }
            let r = toggle(ui, "DONE", true, PINK, vec2(bw, TOUCH));
            m.rec(ui, "button", "learn-done", r.rect);
            if r.clicked() {
                m.set_learn_mode(false);
            }
        });
    });
}

fn tabs(ui: &mut Ui, m: &mut Model, wrap: bool) {
    let body = |ui: &mut Ui, m: &mut Model| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let n = m.active().len();
        let tab = |ui: &mut Ui, m: &mut Model, i: usize, label: String, color: Color32, name: &str| {
            let font = FontId::monospace(13.0);
            let wdt = ui.painter().layout_no_wrap(label.clone(), font, color).size().x + 20.0;
            let r = toggle_text(ui, &label, m.tab == i, color, vec2(wdt.max(TOUCH), TOUCH), color);
            m.rec(ui, "tab", name, r.rect);
            if r.clicked() {
                m.tab = i;
            }
        };
        tab(ui, m, 0, format!("ON ({n})"), Color32::from_rgb(230, 230, 240), "ON");
        for (i, g) in META.groups.iter().enumerate() {
            let list = m.effects_in(&g.key);
            if list.is_empty() {
                continue;
            }
            let on = list.iter().filter(|e| m.patch.on(&e.id)).count();
            let label = if on > 0 { format!("{} ({on})", g.tab) } else { g.tab.clone() };
            tab(ui, m, i + 1, label, rgb(g.color), &g.key);
        }
    };
    if wrap {
        // wide screens: every tab is always in reach, on as many rows as it takes
        ui.horizontal_wrapped(|ui| body(ui, m));
    } else {
        // upright phones: one row that slides sideways, to keep the height for the effects
        egui::ScrollArea::horizontal().id_salt("tabs").max_height(TOUCH + 8.0).show(ui, |ui| ui.horizontal(|ui| body(ui, m)));
    }
}

fn effects_area(ui: &mut Ui, m: &mut Model, wide: bool) {
    tabs(ui, m, wide);
    egui::ScrollArea::vertical().id_salt("strips").auto_shrink([false, false]).show(ui, |ui| {
        if m.tab == 0 {
            let list = m.active();
            if list.is_empty() {
                ui.colored_label(DIM, "Nothing is switched on. Pick a group above and tap an effect.");
            }
            strips(ui, m, &list);
        } else if let Some(g) = META.groups.get(m.tab - 1) {
            ui.colored_label(rgb(g.color), &g.title);
            ui.add(egui::Label::new(RichText::new(&g.where_).color(DIM)).wrap());
            let list = m.effects_in(&g.key);
            strips(ui, m, &list);
        }
        ui.add_space(24.0);
    });
}

/// Side-by-side layout (picture and settings left, effects right), or stacked for upright / small screens.
pub fn is_wide(w: f32, h: f32) -> bool {
    let (w, h) = (w - 16.0, h - 16.0);
    w >= 620.0 && w > h * 1.15
}

/// The whole controls screen.
pub fn draw(ui: &mut Ui, m: &mut Model) {
    m.placed.clear();
    let full = ui.max_rect();
    let pad = 8.0;
    let area = full.shrink(pad);
    let wide = is_wide(full.width(), full.height());
    if wide {
        let left_w = (area.width() * 0.4).clamp(250.0, 372.0);
        let left = Rect::from_min_size(area.min, vec2(left_w, area.height()));
        let right = Rect::from_min_max(egui::pos2(left.right() + 12.0, area.top()), area.max);
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(left));
        lui.set_clip_rect(left.expand(2.0));
        egui::ScrollArea::vertical().id_salt("left").auto_shrink([false, false]).show(&mut lui, |ui| {
            let w = ui.available_width() - 8.0;
            ui.set_max_width(w);
            // on short screens the picture gives way so the play buttons stay in reach
            let pw = w.min(area.height() * 0.42 * m.aspect);
            ui.vertical_centered(|ui| preview(ui, m, pw));
            header(ui, m);
            ui.separator();
            sources_row(ui, m, w);
            switches(ui, m, w);
            ui.separator();
            settings(ui, m, w);
        });
        let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(right));
        rui.set_clip_rect(right.expand(2.0));
        if m.learn_mode {
            learn_bar(&mut rui, m, right.width());
        }
        effects_area(&mut rui, m, true);
    } else {
        // upright phone / narrow window: picture on top, the essentials, then the effects
        let mut cui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        cui.set_clip_rect(area.expand(2.0));
        let ui = &mut cui;
        let w = area.width();
        let pw = w.min(area.height() * 0.3 * m.aspect);
        ui.vertical_centered(|ui| preview(ui, m, pw));
        header(ui, m);
        let half = ((w - 6.0) / 2.0).floor();
        ui.horizontal(|ui| {
            let r = toggle(ui, "SWAP INPUT", false, TEAL, vec2(half, TOUCH));
            m.rec(ui, "button", "swap-input", r.rect);
            if r.clicked() {
                m.popup = Popup::Input;
                m.actions.push(Action::Rescan);
            }
            let r = toggle(ui, if m.show_settings { "HIDE SETTINGS" } else { "SETTINGS" }, m.show_settings, Color32::from_rgb(230, 230, 242), vec2(half, TOUCH));
            m.rec(ui, "button", "settings", r.rect);
            if r.clicked() {
                m.show_settings = !m.show_settings;
            }
        });
        if m.learn_mode {
            learn_bar(ui, m, w);
        }
        if m.show_settings {
            egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
                settings(ui, m, w);
                switches(ui, m, w);
            });
        } else {
            effects_area(ui, m, false);
        }
    }
    popups(ui.ctx().clone(), m, full);
}

fn window<R>(ctx: &egui::Context, title: &str, full: Rect, max: Vec2, add: impl FnOnce(&mut Ui) -> R) {
    let size = vec2(max.x.min(full.width() - 16.0), max.y.min(full.height() - 16.0));
    egui::Window::new(title).collapsible(false).resizable(false).fixed_size(size)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.set_width(size.x - 16.0);
            ui.set_max_height(size.y - 40.0);
            add(ui);
        });
}

fn row(ui: &mut Ui, m: &mut Model, name: &str, text: &str, selected: bool) -> bool {
    let w = ui.available_width();
    let r = toggle(ui, text, selected, TEAL, vec2(w, TOUCH));
    m.rec(ui, "row", name, r.rect);
    r.clicked()
}

fn popups(ctx: egui::Context, m: &mut Model, full: Rect) {
    match m.popup {
        Popup::None => {}
        Popup::Input => window(&ctx, "SWAP INPUT", full, vec2(760.0, 620.0), |ui| {
            let mut pick: Option<String> = None;
            if !m.single_window {
                ui.horizontal(|ui| {
                    ui.label("LOAD INTO");
                    for (second, label) in [(false, "MAIN INPUT"), (true, "2ND SOURCE")] {
                        if toggle(ui, label, m.input_second == second, TEAL, vec2(130.0, TOUCH)).clicked() {
                            m.input_second = second;
                        }
                    }
                });
            }
            let current = if m.input_second { m.src2.clone() } else { m.target.clone() };
            let h = ui.available_height() - TOUCH - 14.0;
            egui::ScrollArea::vertical().id_salt("inputs").max_height(h.max(120.0)).auto_shrink([false, false]).show(ui, |ui| {
                ui.colored_label(Color32::from_rgb(153, 255, 230), "CAPTURE CARDS AND CAMERAS  (live)");
                if m.devices.is_empty() {
                    ui.colored_label(DIM, "  none found: plug one in and press RESCAN");
                }
                for d in m.devices.clone() {
                    if row(ui, m, &d.target, &d.label, d.target == current) {
                        pick = Some(d.target.clone());
                    }
                    if d.target == current && !m.input_second && !d.modes.is_empty() {
                        let mut items = vec![(String::new(), "auto (most real frames)".to_string())];
                        items.extend(d.modes.iter().map(|x| (x.clone(), x.clone())));
                        let cur = m.capmode.clone();
                        if let Some(v) = combo(ui, m, "CAPTURE", &cur, &items, 260.0) {
                            m.capmode = v.clone();
                            m.actions.push(Action::CapMode(v));
                        }
                    }
                }
                ui.add_space(6.0);
                ui.colored_label(Color32::from_rgb(153, 255, 230), "VIDEOS  (loop in real time)");
                if m.input_second && row(ui, m, "none", "(none)", current.is_empty()) {
                    pick = Some(String::new());
                }
                for f in m.files.clone() {
                    if row(ui, m, &f.target, &f.label, f.target == current) {
                        pick = Some(f.target.clone());
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let bw = ((ui.available_width() - 12.0) / 3.0).floor();
                if toggle(ui, "OPEN VIDEO FILE", false, TEAL, vec2(bw, TOUCH)).clicked() {
                    m.actions.push(Action::PickVideo { second: m.input_second });
                    m.popup = Popup::None;
                }
                if toggle(ui, "RESCAN", false, OFF, vec2(bw, TOUCH)).clicked() {
                    m.actions.push(Action::Rescan);
                }
                let r = toggle(ui, "CLOSE", false, OFF, vec2(bw, TOUCH));
                m.rec(ui, "button", "close", r.rect);
                if r.clicked() {
                    m.popup = Popup::None;
                }
            });
            if let Some(t) = pick {
                m.actions.push(Action::OpenSource { second: m.input_second, target: t });
                m.popup = Popup::None;
            }
        }),
        Popup::Screens => window(&ctx, "SCREENS", full, vec2(560.0, 560.0), |ui| {
            let lists: &[(bool, &str)] = if m.single_window { &[(false, "OUTPUT FULLSCREEN ON:")] }
                                         else { &[(false, "OUTPUT FULLSCREEN ON:"), (true, "CONTROLS FULLSCREEN ON:")] };
            egui::ScrollArea::vertical().id_salt("screens").max_height(ui.available_height() - TOUCH - 14.0).show(ui, |ui| {
                for (controls, title) in lists {
                    ui.colored_label(Color32::from_rgb(153, 255, 230), *title);
                    let cur = if *controls { m.ui_screen } else { m.out_screen };
                    for (i, label) in m.monitors.clone().iter().enumerate() {
                        let tag = if i == m.builtin_screen && m.monitors.len() > 1 { "  (built-in screen)" } else { "" };
                        if row(ui, m, &format!("screen{controls}{i}"), &format!("{}. {label}{tag}", i + 1), cur == Some(i)) {
                            m.actions.push(Action::Screen { controls: *controls, monitor: Some(i) });
                        }
                    }
                    if row(ui, m, &format!("window{controls}"), "in a window", cur.is_none()) {
                        m.actions.push(Action::Screen { controls: *controls, monitor: None });
                    }
                    ui.add_space(6.0);
                }
            });
            if toggle(ui, "CLOSE", false, OFF, vec2(120.0, TOUCH)).clicked() {
                m.popup = Popup::None;
            }
        }),
        Popup::Learn => window(&ctx, "MIDI LEARN", full, vec2(420.0, 220.0), |ui| {
            let target = m.midi.learning.clone().or(m.midi.learned.as_ref().map(|l| l.0.clone()));
            if let Some(t) = &target {
                ui.colored_label(PINK, m.target_label(t));
            }
            if let Some(t) = m.midi.learning.clone() {
                ui.label("Move a knob / fader or press a button on your controller...");
                let cur = m.midi.control_for(&t).cloned();
                ui.colored_label(DIM, format!("now: {}", cur.as_deref().map(control_label).unwrap_or("not bound".into())));
                ui.horizontal(|ui| {
                    if cur.is_some() && toggle(ui, "UNBIND", false, OFF, vec2(110.0, TOUCH)).clicked() {
                        m.midi.unbind(&t);
                        m.midi.learning = None;
                        m.popup = Popup::None;
                    }
                    if toggle(ui, "CANCEL", false, OFF, vec2(110.0, TOUCH)).clicked() {
                        m.midi.learning = None;
                        m.popup = Popup::None;
                    }
                });
            } else {
                if let Some((_, c)) = &m.midi.learned {
                    ui.label(format!("bound to {}", control_label(c)));
                }
                if toggle(ui, "OK", false, TEAL, vec2(110.0, TOUCH)).clicked() {
                    m.popup = Popup::None;
                }
            }
        }),
        Popup::Midi => window(&ctx, "MIDI", full, vec2(680.0, 600.0), |ui| {
            ui.colored_label(PINK, format!("CONTROLLERS: {}", if m.midi_ports.is_empty() { "none".into() } else { m.midi_ports.join(", ") }));
            if !m.midi_ports.is_empty() {
                let mut items = vec![(String::new(), "all controllers".to_string())];
                items.extend(m.midi_ports.iter().map(|p| (p.clone(), p.clone())));
                let cur = m.midi.only.clone();
                if let Some(v) = combo(ui, m, "MIDI IN", &cur, &items, 260.0) {
                    m.midi.only = v;
                }
            }
            ui.label(format!("last message: {}", if m.midi.last.is_empty() { "-" } else { &m.midi.last }));
            ui.add(egui::Label::new(RichText::new(if m.single_window {
                "MIDI LEARN in the settings: tap a button or knob, move a control to bind it, tap the next one. Or long-press one."
            } else {
                "Right-click or long-press any button or knob, then move a control to bind it."
            }).color(DIM)).wrap());
            ui.separator();
            let h = ui.available_height() - TOUCH - 14.0;
            egui::ScrollArea::vertical().id_salt("binds").max_height(h.max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
                if m.midi.bindings.is_empty() {
                    ui.colored_label(DIM, "no bindings yet");
                }
                let mut list: Vec<(String, String)> = m.midi.bindings.iter().map(|(c, t)| (c.clone(), t.clone())).collect();
                list.sort_by_key(|(_, t)| m.target_label(t));
                for (c, t) in list {
                    ui.horizontal(|ui| {
                        ui.add_sized([110.0, 20.0], egui::Label::new(control_label(&c)));
                        if ui.small_button("unbind").clicked() {
                            m.midi.unbind(&t);
                        }
                        ui.add(egui::Label::new(m.target_label(&t)).truncate());
                    });
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                let bw = ((ui.available_width() - 18.0) / 4.0).floor();
                if toggle(ui, "EXPORT", false, OFF, vec2(bw, TOUCH)).clicked() {
                    m.actions.push(Action::ExportBindings);
                }
                if toggle(ui, "IMPORT", false, OFF, vec2(bw, TOUCH)).clicked() {
                    m.actions.push(Action::ImportBindings);
                }
                if toggle(ui, "CLEAR ALL", false, OFF, vec2(bw, TOUCH)).clicked() {
                    m.midi.clear();
                }
                if toggle(ui, "CLOSE", false, OFF, vec2(bw, TOUCH)).clicked() {
                    m.popup = Popup::None;
                }
            });
        }),
        Popup::Scenes => window(&ctx, "SCENES", full, vec2(540.0, 560.0), |ui| {
            ui.colored_label(DIM, "A scene is every knob plus the MIDI bindings.");
            ui.horizontal(|ui| {
                let bw = ((ui.available_width() - 12.0) / 3.0).floor();
                for (cmd, label) in [("scene_prev", "< PREV"), ("scene_next", "NEXT >")] {
                    let r = toggle(ui, label, false, OFF, vec2(bw, TOUCH));
                    if r.clicked() && !m.learn_mode {
                        m.commands.push(cmd.to_string());
                    }
                    learnable(ui, m, &r, &format!("A:{cmd}"));
                }
                if toggle(ui, "SAVE NEW", false, PINK, vec2(bw, TOUCH)).clicked() {
                    m.commands.push("scene_save".to_string());
                }
            });
            ui.separator();
            let h = ui.available_height() - TOUCH - 14.0;
            egui::ScrollArea::vertical().id_salt("scenes").max_height(h.max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
                for name in m.scenes.clone() {
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 190.0;
                        if toggle(ui, &name, name == m.scene, TEAL, vec2(w.max(100.0), TOUCH)).clicked() {
                            m.commands.push(format!("scene_load:{name}"));
                        }
                        if toggle(ui, "overwrite", false, OFF, vec2(96.0, TOUCH)).clicked() {
                            m.commands.push(format!("scene_save:{name}"));
                        }
                        if toggle(ui, "delete", false, OFF, vec2(76.0, TOUCH)).clicked() {
                            m.commands.push(format!("scene_delete:{name}"));
                        }
                    });
                }
            });
            if toggle(ui, "CLOSE", false, OFF, vec2(120.0, TOUCH)).clicked() {
                m.popup = Popup::None;
            }
        }),
    }
}
