//! Layout tests: the controls are laid out headless at phone, tablet and desktop sizes, and every control
//! must be on screen, big enough to touch, and not on top of another one. Also taps and drags really work.
use bummycore::meta::META;
use bummycore::ui::{self, Model, Placed, Popup, Source, TOUCH};
use egui::{pos2, vec2, Event, PointerButton, Pos2, RawInput, Rect};

/// (name, width, height) in points
const SCREENS: &[(&str, f32, f32)] = &[
    ("small phone, sideways", 667.0, 375.0),
    ("Android phone, sideways", 800.0, 360.0),
    ("iPhone 16, sideways", 852.0, 393.0),
    ("big phone, sideways", 932.0, 430.0),
    ("small phone, upright", 360.0, 640.0),
    ("iPhone 16, upright", 393.0, 852.0),
    ("big phone, upright", 430.0, 932.0),
    ("tablet, sideways", 1180.0, 820.0),
    ("tablet, upright", 820.0, 1180.0),
    ("Steam Deck", 1280.0, 800.0),
    ("desktop window", 1280.0, 760.0),
    ("1080p", 1920.0, 1080.0),
];

struct Rig {
    ctx: egui::Context,
    m: Model,
    size: egui::Vec2,
    t: f64,
}

impl Rig {
    fn new(w: f32, h: f32) -> Self {
        let ctx = egui::Context::default();
        ui::style(&ctx);
        let mut m = Model { record: true, ..Default::default() };
        m.devices = vec![Source { label: "USB3 Video (/dev/video0)".into(), target: "/dev/video0".into(), modes: vec!["mjpeg 1920x1080@60".into()] }];
        m.files = (0..12).map(|i| Source { label: format!("clip-{i}.mp4"), target: format!("/v/clip-{i}.mp4"), modes: vec![] }).collect();
        m.monitors = vec!["eDP-1 1280x800 @ 90 Hz".into(), "DP-1 1920x1080 @ 60 Hz".into()];
        m.midi_ports = vec!["MIDI Mix".into()];
        m.target = "/dev/video0".into();
        m.stats.source = "mjpeg 1920x1080@60".into();
        let mut r = Rig { ctx, m, size: vec2(w, h), t: 0.0 };
        r.frames(3, vec![]);
        r
    }
    fn frames(&mut self, n: usize, events: Vec<Event>) {
        let mut events = Some(events);
        for _ in 0..n {
            self.t += 1.0 / 60.0;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.t),
                events: events.take().unwrap_or_default(),
                ..Default::default()
            };
            let m = &mut self.m;
            let mut out = self.ctx.run_ui(input, |ui| ui::draw(ui, m));
            out.textures_delta.clear();
        }
    }
    /// What a shell sends for one finger: the touch itself plus the pointer events egui acts on.
    fn finger(phase: egui::TouchPhase, p: Pos2) -> Vec<Event> {
        let touch = Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(1), phase, pos: p, force: None };
        let button = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        match phase {
            egui::TouchPhase::Start => vec![touch, Event::PointerMoved(p), button(true)],
            egui::TouchPhase::Move => vec![touch, Event::PointerMoved(p)],
            _ => vec![touch, button(false), Event::PointerGone],
        }
    }
    fn tap(&mut self, p: Pos2) {
        self.frames(1, Self::finger(egui::TouchPhase::Start, p));
        self.frames(1, Self::finger(egui::TouchPhase::End, p));
        self.frames(2, vec![]);
    }
    fn drag(&mut self, from: Pos2, by: egui::Vec2) {
        self.frames(1, Self::finger(egui::TouchPhase::Start, from));
        for i in 1..=8 {
            self.frames(1, Self::finger(egui::TouchPhase::Move, from + by * (i as f32 / 8.0)));
        }
        for _ in 0..6 {
            self.frames(1, Self::finger(egui::TouchPhase::Move, from + by)); // hold still: no fling on release
        }
        self.frames(1, Self::finger(egui::TouchPhase::End, from + by));
        self.frames(30, vec![]);
    }
    /// Scroll a control into view the way a finger would (drag its panel), and return its centre.
    fn reach(&mut self, kind: &str, name: &str) -> Option<Pos2> {
        for _ in 0..12 {
            let p = self.find(kind, name)?.clone();
            let vis = p.clip.intersect(Rect::from_min_size(Pos2::ZERO, self.size));
            if vis.shrink(2.0).contains(p.rect.center()) {
                return Some(p.rect.center());
            }
            let c = p.rect.center();
            let by = vec2(if c.x > vis.right() { -(vis.width() * 0.5) } else if c.x < vis.left() { vis.width() * 0.5 } else { 0.0 },
                          if c.y > vis.bottom() { -(vis.height() * 0.5) } else if c.y < vis.top() { vis.height() * 0.5 } else { 0.0 });
            // start near the panel's left edge: labels and buttons there let a drag scroll (knobs would take it)
            let from = pos2(if by.x != 0.0 { vis.center().x } else { vis.left() + 20.0 }, if by.y != 0.0 { vis.center().y } else { c.y.clamp(vis.top() + 3.0, vis.bottom() - 3.0) });
            self.drag(from, by);
        }
        None
    }
    fn find(&self, kind: &str, name: &str) -> Option<&Placed> {
        self.m.placed.iter().find(|p| p.kind == kind && p.name == name)
    }
}

/// Rules every control must meet at every size.
fn check(name: &str, w: f32, h: f32, placed: &[Placed], what: &str) {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
    assert!(!placed.is_empty(), "{name} / {what}: nothing was laid out");
    for p in placed {
        let r = p.rect;
        let at = format!("{name} ({w}x{h}) / {what}: {} '{}' at {r:?}", p.kind, p.name);
        assert!(r.width() > 0.0 && r.height() > 0.0, "{at} has no size");
        // sideways: nothing may hang off the screen or out of its panel (tabs scroll sideways by design)
        let slides = p.kind == "tab" && !ui::is_wide(w, h); // stacked layout: the tab row slides sideways
        if !slides {
            assert!(r.left() >= screen.left() - 0.5 && r.right() <= screen.right() + 0.5, "{at} hangs off the side of the screen");
            assert!(r.left() >= p.clip.left() - 2.5 && r.right() <= p.clip.right() + 2.5, "{at} is cut off sideways by its panel {:?}", p.clip);
        }
        if matches!(p.kind, "button" | "tab" | "row" | "knob") {
            assert!(r.width() >= TOUCH - 0.5 && r.height() >= TOUCH - 0.5, "{at} is too small to touch (needs {TOUCH}pt)");
        }
    }
    // controls of the same kind never overlap
    for kind in ["strip", "button", "knob", "tab", "row"] {
        let list: Vec<&Placed> = placed.iter().filter(|p| p.kind == kind).collect();
        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                let o = a.rect.intersect(b.rect);
                assert!(!(o.width() > 1.0 && o.height() > 1.0), "{name} / {what}: {kind} '{}' overlaps '{}'", a.name, b.name);
            }
        }
    }
    // each knob and effect button sits inside its own strip
    for s in placed.iter().filter(|p| p.kind == "strip") {
        for p in placed.iter().filter(|p| (p.kind == "knob" || p.kind == "button") && (p.name == s.name || p.name.starts_with(&format!("{}_", s.name)))) {
            assert!(s.rect.expand(1.0).contains_rect(p.rect), "{name} / {what}: {} '{}' sticks out of its strip", p.kind, p.name);
        }
    }
}

#[test]
fn every_screen_every_tab() {
    for &(name, w, h) in SCREENS {
        let mut rig = Rig::new(w, h);
        let pv = rig.find("preview", "preview").expect("preview").rect;
        assert!(pv.width() >= 200.0 && pv.height() >= 100.0, "{name}: the picture preview is too small: {pv:?}");
        assert!(Rect::from_min_size(Pos2::ZERO, vec2(w, h)).contains_rect(pv), "{name}: the preview is off screen");
        for tab in 0..=META.groups.len() {
            rig.m.tab = tab;
            rig.frames(3, vec![]);
            check(name, w, h, &rig.m.placed, &format!("tab {tab}"));
            if tab > 0 {
                let g = &META.groups[tab - 1];
                let want = rig.m.effects_in(&g.key).len();
                let got = rig.m.placed.iter().filter(|p| p.kind == "strip").count();
                assert_eq!(got, want, "{name}: tab {} shows {got} of {want} effects", g.tab);
            }
        }
    }
}

#[test]
fn every_effect_is_reachable_once() {
    let rig = Rig::new(1280.0, 760.0);
    let mut seen = std::collections::HashSet::new();
    for g in &META.groups {
        for e in rig.m.effects_in(&g.key) {
            assert!(seen.insert(e.id.clone()), "{} is in two tabs", e.id);
        }
    }
    assert_eq!(seen.len(), META.effects.len());
}

#[test]
fn popups_fit_every_screen() {
    for &(name, w, h) in SCREENS {
        for popup in [Popup::Input, Popup::Screens, Popup::Midi, Popup::Scenes, Popup::Learn] {
            let mut rig = Rig::new(w, h);
            rig.m.scenes = (1..=9).map(|i| format!("scene-{i:02}")).collect();
            rig.m.midi.learn("P:phaser");
            rig.m.popup = popup;
            rig.frames(4, vec![]);
            let rows: Vec<Placed> = rig.m.placed.iter().filter(|p| p.kind == "row" || p.name == "close").cloned().collect();
            if !rows.is_empty() {
                check(name, w, h, &rows, &format!("{popup:?} popup"));
            }
        }
    }
}

#[test]
fn zoom_keeps_everything_on_screen() {
    // zooming in makes the screen smaller in points: the layout must still hold
    for &(name, w, h) in &[("Steam Deck", 1280.0f32, 800.0f32), ("iPhone 16, sideways", 852.0, 393.0)] {
        for zoom in [0.7f32, 1.0, 1.3, 1.6, 2.0] {
            let mut rig = Rig::new((w / zoom).round(), (h / zoom).round());
            rig.m.tab = 6;
            rig.frames(3, vec![]);
            check(name, (w / zoom).round(), (h / zoom).round(), &rig.m.placed, &format!("zoom {zoom}"));
        }
    }
}

#[test]
fn tapping_and_dragging_work() {
    for &(name, w, h) in &[("Steam Deck", 1280.0f32, 800.0f32), ("iPhone 16, sideways", 852.0, 393.0), ("iPhone 16, upright", 393.0, 852.0)] {
        let mut rig = Rig::new(w, h);
        // open the MODULATE tab by tapping it, then switch PHASER on
        let tab = rig.reach("tab", "MOD").unwrap_or_else(|| panic!("{name}: can't get to the MODULATE tab"));
        rig.tap(tab);
        assert!(rig.m.tab > 0 && META.groups[rig.m.tab - 1].key == "MOD", "{name}: tapping the MODULATE tab at {tab:?} did not open it (tab {})", rig.m.tab);
        let b = rig.reach("button", "phaser").expect("phaser button");
        rig.tap(b);
        assert_eq!(rig.m.patch.g("phaser"), 1.0, "{name}: tapping PHASER did not switch it on");
        rig.tap(b);
        assert_eq!(rig.m.patch.g("phaser"), 0.0, "{name}: tapping PHASER again did not switch it off");
        // drag the AMOUNT knob up
        let k = rig.reach("knob", "phaser").expect("phaser knob");
        rig.drag(k, vec2(0.0, -60.0));
        let v = rig.m.patch.g("phaser");
        assert!(v > 0.2 && v < 0.6, "{name}: dragging the knob up 60pt gave {v}");
        rig.drag(k, vec2(0.0, 200.0));
        assert_eq!(rig.m.patch.g("phaser"), 0.0, "{name}: dragging the knob down did not reach zero");
        // KILL ALL is a command for the app
        if rig.find("button", "kill").is_some() {
            let p = rig.reach("button", "kill").unwrap_or_else(|| panic!("{name}: can't scroll to KILL ALL"));
            rig.tap(p);
            assert!(rig.m.commands.contains(&"kill".to_string()), "{name}: KILL ALL did nothing");
        }
        // SWAP INPUT opens the menu; picking a video asks the shell to open it
        let s = rig.reach("button", "swap-input").expect("swap input");
        rig.tap(s);
        assert_eq!(rig.m.popup, Popup::Input, "{name}: SWAP INPUT did not open");
        let r = rig.find("row", "/v/clip-1.mp4").expect("video row").rect.center();
        rig.tap(r);
        assert!(rig.m.actions.iter().any(|a| matches!(a, ui::Action::OpenSource { target, .. } if target == "/v/clip-1.mp4")),
                "{name}: picking a video did nothing");
        assert_eq!(rig.m.popup, Popup::None);
    }
}

/// One controller message, then what the app does every frame: apply the queue to the patch.
fn controller(rig: &mut Rig, msg: [u8; 3]) {
    std::thread::sleep(std::time::Duration::from_millis(3)); // a control counts only if it moved after the pick
    rig.m.midi.push("MIDI Mix", msg);
    let m = &mut rig.m;
    m.midi.process(&mut m.patch);
    std::thread::sleep(std::time::Duration::from_millis(60)); // a knob settles once no "send all" burst followed
    m.midi.process(&mut m.patch);
    rig.frames(2, vec![]);
}

#[test]
fn learn_mode_binds_one_control_after_another() {
    for &(name, w, h) in &[("iPhone 16, sideways", 852.0f32, 393.0f32), ("iPhone 16, upright", 393.0, 852.0), ("small phone, upright", 360.0, 640.0)] {
        let mut rig = Rig::new(w, h);
        rig.m.single_window = true;
        rig.frames(2, vec![]);
        let stacked = !ui::is_wide(w, h);
        // the switch is in the settings: behind the SETTINGS button when the screen is upright
        if stacked {
            let s = rig.reach("button", "settings").expect("settings button");
            rig.tap(s);
        }
        let l = rig.reach("button", "learn-mode").unwrap_or_else(|| panic!("{name}: no MIDI LEARN switch in the settings"));
        rig.tap(l);
        assert!(rig.m.learn_mode, "{name}: tapping MIDI LEARN did not switch learn mode on");
        assert_eq!(rig.m.popup, Popup::None);
        assert!(rig.find("button", "learn-done").is_some(), "{name}: learn mode shows no bar");

        // a tap on a switch picks it instead of flipping it; a button on the controller then binds it
        let before = rig.m.patch.drift;
        let d = rig.reach("button", "drift").expect("drift");
        rig.tap(d);
        assert_eq!(rig.m.patch.drift, before, "{name}: in learn mode a tap still flipped DRIFT");
        assert_eq!(rig.m.midi.learning.as_deref(), Some("B:drift"), "{name}: tapping DRIFT did not pick it");
        controller(&mut rig, [0x90, 1, 127]);
        assert_eq!(rig.m.midi.control_for("B:drift").map(String::as_str), Some("note:1:1"), "{name}: DRIFT was not bound");
        assert!(rig.m.learn_mode, "{name}: learn mode ended by itself after one binding");
        assert_eq!(rig.m.popup, Popup::None, "{name}: learn mode opened a popup");

        // on to the effects without leaving learn mode: tabs and SETTINGS still work as usual
        if stacked {
            let s = rig.reach("button", "settings").expect("settings button");
            rig.tap(s);
            assert!(!rig.m.show_settings, "{name}: SETTINGS did not close in learn mode");
        }
        let tab = rig.reach("tab", "MOD").expect("MODULATE tab");
        rig.tap(tab);
        assert!(rig.m.tab > 0 && META.groups[rig.m.tab - 1].key == "MOD", "{name}: tabs do not work in learn mode");
        let b = rig.reach("button", "phaser").expect("phaser button");
        rig.tap(b);
        assert_eq!(rig.m.patch.g("phaser"), 0.0, "{name}: in learn mode a tap still switched PHASER on");
        assert_eq!(rig.m.midi.learning.as_deref(), Some("T:phaser"));
        controller(&mut rig, [0x90, 2, 127]);
        assert_eq!(rig.m.midi.control_for("T:phaser").map(String::as_str), Some("note:1:2"));

        // a knob: touching or dragging it picks it and leaves its value alone; a controller knob binds it
        let k = rig.reach("knob", "phaser").expect("phaser knob");
        rig.drag(k, vec2(0.0, -60.0));
        assert_eq!(rig.m.patch.g("phaser"), 0.0, "{name}: in learn mode a drag still turned the knob");
        assert_eq!(rig.m.midi.learning.as_deref(), Some("P:phaser"), "{name}: dragging the knob did not pick it");
        controller(&mut rig, [0xB0, 16, 64]);
        assert_eq!(rig.m.midi.control_for("P:phaser").map(String::as_str), Some("cc:1:16"), "{name}: the knob was not bound");
        assert_eq!(rig.m.midi.bindings.len(), 3);
        assert!(rig.m.learn_mode);
        assert!(rig.m.midi.changed, "{name}: the new bindings are not marked for saving");
        check(name, w, h, &rig.m.placed, "learn mode on");

        // picking a bound control offers UNBIND
        rig.tap(b);
        let u = rig.reach("button", "learn-unbind").unwrap_or_else(|| panic!("{name}: no UNBIND for a bound control"));
        rig.tap(u);
        assert!(rig.m.midi.control_for("T:phaser").is_none(), "{name}: UNBIND did nothing");
        assert_eq!(rig.m.midi.bindings.len(), 2);

        // DONE ends it, and taps work the controls again
        let done = rig.reach("button", "learn-done").expect("DONE");
        rig.tap(done);
        assert!(!rig.m.learn_mode, "{name}: DONE did not end learn mode");
        assert!(rig.m.midi.learning.is_none());
        assert!(rig.find("button", "learn-done").is_none(), "{name}: the bar stays after learn mode ended");
        let was_on = rig.m.patch.on("phaser");
        let b = rig.reach("button", "phaser").expect("phaser button");
        rig.tap(b);
        assert_eq!(rig.m.patch.on("phaser"), !was_on, "{name}: after learn mode a tap does not work PHASER");
    }
}

#[test]
fn learn_mode_fits_every_screen() {
    for &(name, w, h) in SCREENS {
        let mut rig = Rig::new(w, h);
        rig.m.single_window = true;
        rig.m.set_learn_mode(true);
        for (settings, target) in [(false, None), (true, None), (false, Some("P:phaser_x")), (true, Some("A:kill"))] {
            rig.m.show_settings = settings;
            rig.m.tab = 6;
            if let Some(t) = target {
                rig.m.midi.bind("cc:1:16", t);
                rig.m.midi.learn(t); // the longest bar: a picked control that is already bound (UNBIND and DONE)
            }
            rig.frames(3, vec![]);
            let what = format!("learn mode, settings {settings}, picked {target:?}");
            check(name, w, h, &rig.m.placed, &what);
            assert!(rig.find("button", "learn-done").is_some(), "{name} / {what}: no DONE");
            assert_eq!(rig.find("button", "learn-unbind").is_some(), target.is_some(), "{name} / {what}: UNBIND");
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
            for b in ["learn-done", "learn-unbind"] {
                if let Some(p) = rig.find("button", b) {
                    assert!(screen.contains_rect(p.rect), "{name} / {what}: {b} is off screen at {:?}", p.rect);
                }
            }
        }
    }
}

#[test]
fn learn_mode_switch_is_for_touch_screens() {
    // with a mouse there is right-click: the desktop controls stay as they are
    let mut rig = Rig::new(1280.0, 800.0);
    rig.frames(2, vec![]);
    assert!(rig.find("button", "learn-mode").is_none(), "the desktop controls grew a MIDI LEARN switch");
    // right-click still opens the learn popup there
    let b = rig.reach("button", "drift").expect("drift");
    let click = |pressed| Event::PointerButton { pos: b, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    rig.frames(1, vec![Event::PointerMoved(b), click(true)]);
    rig.frames(1, vec![click(false)]);
    rig.frames(2, vec![]);
    assert_eq!(rig.m.popup, Popup::Learn);
    assert_eq!(rig.m.midi.learning.as_deref(), Some("B:drift"));
}

#[test]
fn hidden_effects_stay_hidden() {
    let mut rig = Rig::new(852.0, 393.0);
    rig.m.hidden = ["jpeg", "h264drop", "h264rep"].iter().map(|s| s.to_string()).collect();
    rig.frames(2, vec![]);
    assert!(rig.find("tab", "CODEC").is_none(), "an empty group still has a tab");
    let _ = pos2(0.0, 0.0);
}
