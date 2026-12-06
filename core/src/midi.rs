//! MIDI bindings: learn, knobs, buttons, lights, KILL ALL latching. A port of bummybend/midi.py.
//! The shell (desktop, Android, iOS) delivers raw messages with `push` and sends what `take_out` returns.
//!
//! control  "cc:CH:NUM" a knob / fader / CC button, "note:CH:NUM" a pad / button,
//!          "dump:1:0" a button that sends every control's position at once (the AKAI MIDI Mix's SEND ALL)
//! target   "P:key" a knob value, "T:eid" an effect's on/off, "B:key" a switch, "A:name" an action
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::patch::Patch;

/// "back at zero" for latched faders (a quick move can skip 0)
const ZERO: f64 = 3.0 / 127.0;
pub const ACTIONS: [(&str, &str); 6] = [("random", "RANDOM"), ("kill", "KILL ALL"), ("snap", "SNAP"), ("scene_next", "NEXT SCENE"),
                                        ("scene_prev", "PREVIOUS SCENE"), ("fullscreen", "OUTPUT FULLSCREEN")];
/// The app has more commands than these (saving, loading and deleting scenes by name): they belong to its own
/// menus. Only the ones above may be bound to a controller, so a bindings file from someone else cannot make
/// a button touch files.
fn is_action(name: &str) -> bool {
    ACTIONS.iter().any(|(k, _)| *k == name)
}

/// What a control may be bound to: an effect's button (T), a knob (P), a switch (B) or one of `ACTIONS` (A).
fn bindable(target: &str) -> bool {
    match target.split_once(':') {
        Some(("A", name)) => is_action(name),
        Some(("T" | "P" | "B", name)) => !name.is_empty(),
        _ => false,
    }
}

/// A "send everything" button has no message of its own: it shows up as this many different knobs and
/// faders moving within a few milliseconds, which no hand can do.
const DUMP_CONTROLS: usize = 10;
const DUMP_WINDOW: Duration = Duration::from_millis(40);
pub const DUMP: &str = "dump:1:0";

pub fn control_label(key: &str) -> String {
    if key == DUMP {
        return "SEND ALL button".to_string();
    }
    let p: Vec<&str> = key.split(':').collect();
    if p.len() != 3 {
        return key.to_string();
    }
    format!("{} {}{}", if p[0] == "cc" { "CC" } else { "note" }, p[2], if p[1] != "1" { format!(" ch {}", p[1]) } else { String::new() })
}

#[derive(Default)]
pub struct Midi {
    pub bindings: BTreeMap<String, String>,
    pub learning: Option<String>,
    pub learned: Option<(String, String)>,
    pub last: String,
    pub latched: HashSet<String>,
    /// listen to this port only ("" = every connected controller)
    pub only: String,
    pub changed: bool,
    values: HashMap<String, f64>,
    held: HashMap<String, bool>,
    leds: HashMap<String, bool>,
    learn_t: Option<Instant>,
    queue: Vec<(String, [u8; 3], Instant)>,
    out: Vec<[u8; 3]>,
    recent: Vec<(Instant, String)>,
    dump_until: Option<Instant>,
    pending_learn: Option<(Instant, String)>,
    /// knob moves just applied (when, knob, value before): taken back if they turn out to be a dump's first messages
    undo: Vec<(Instant, String, f64)>,
    /// each controller's place in its byte stream (see `drain`)
    parsers: HashMap<String, Parser>,
    heard: HashSet<String>,
}

/// Controller bytes on their way to the app. The system's MIDI thread only appends here, which never waits for
/// the renderer (Android closes a MIDI port for good when its reader falls behind); the renderer takes
/// everything once a frame with `Midi::drain`.
pub struct Inbox {
    waiting: std::sync::Mutex<Vec<(String, Vec<u8>, Instant)>>,
}

impl Inbox {
    /// More than this many unread pieces means the renderer has stopped: the oldest are dropped.
    const MOST: usize = 4096;
    pub const fn new() -> Self {
        Inbox { waiting: std::sync::Mutex::new(Vec::new()) }
    }
    pub fn push(&self, port: &str, bytes: &[u8]) {
        let mut q = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() >= Self::MOST {
            q.remove(0);
        }
        q.push((port.to_string(), bytes.to_vec(), Instant::now()));
    }
    fn take(&self) -> Vec<(String, Vec<u8>, Instant)> {
        std::mem::take(&mut *self.waiting.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Default for Inbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Midi {
    pub fn push(&mut self, port: &str, msg: [u8; 3]) {
        self.queue.push((port.to_string(), msg, Instant::now()));
    }
    /// Queue what the inbox holds: raw bytes become messages, each with the moment its bytes arrived.
    pub fn drain(&mut self, inbox: &Inbox) {
        for (port, bytes, at) in inbox.take() {
            let mut msgs = Vec::new();
            self.parsers.entry(port.clone()).or_default().feed(&bytes, |m| msgs.push(m));
            if !msgs.is_empty() && self.heard.insert(port.clone()) {
                log::info!("midi: first message from {port}: {:02x?} ({} bindings loaded)", msgs[0], self.bindings.len());
            }
            self.queue.extend(msgs.into_iter().map(|m| (port.clone(), m, at)));
        }
    }
    pub fn learn(&mut self, target: &str) {
        self.learning = Some(target.to_string());
        self.learned = None;
        self.learn_t = Some(Instant::now()); // only a control moved after this counts
    }
    pub fn control_for(&self, target: &str) -> Option<&String> {
        self.bindings.iter().find(|(_, t)| t.as_str() == target).map(|(c, _)| c)
    }
    pub fn bind(&mut self, control: &str, target: &str) {
        self.bindings.retain(|_, t| t != target); // one control per target, one target per control
        self.bindings.insert(control.to_string(), target.to_string());
        self.leds.remove(control);
        self.changed = true;
    }
    pub fn unbind(&mut self, target: &str) {
        let gone: Vec<String> = self.bindings.iter().filter(|(_, t)| t.as_str() == target).map(|(c, _)| c.clone()).collect();
        for c in gone {
            self.bindings.remove(&c);
            self.light(&c, false);
        }
        self.changed = true;
    }
    pub fn clear(&mut self) {
        for c in self.bindings.keys().cloned().collect::<Vec<_>>() {
            self.light(&c, false);
        }
        self.bindings.clear();
        self.changed = true;
    }
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"bummybend": "midi bindings", "version": 1, "bindings": self.bindings})
    }
    pub fn from_json(&mut self, data: &serde_json::Value) {
        let b = data.get("bindings").unwrap_or(data);
        if let Some(obj) = b.as_object() {
            self.bindings = obj.iter().filter(|(k, v)| k.matches(':').count() == 2 && v.as_str().is_some_and(bindable))
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect();
            self.leds.clear();
            self.changed = true;
        }
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(&self.to_json()).unwrap())
    }
    pub fn load(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        self.from_json(&serde_json::from_str(&text).map_err(|e| e.to_string())?);
        Ok(())
    }

    /// Latch every fader/knob bound to one of `targets`: it does nothing until it is brought back to zero.
    pub fn latch(&mut self, targets: &HashSet<String>) {
        for (c, t) in &self.bindings {
            if targets.contains(t) && c.starts_with("cc:") && self.values.get(c).copied().unwrap_or(1.0) > ZERO {
                self.latched.insert(c.clone());
            }
        }
    }

    /// Apply queued messages to the patch. Returns the actions to run (e.g. "kill", "random").
    pub fn process(&mut self, p: &mut Patch) -> Vec<String> {
        let mut actions = Vec::new();
        #[allow(unused_assignments)]
        let mut dump_fired = false;
        // a knob moved during learn becomes the binding once it is clear no dump followed it
        if let Some((pt, key)) = self.pending_learn.clone() {
            if self.learning.is_none() {
                self.pending_learn = None;
            } else if pt.elapsed() > DUMP_WINDOW {
                let target = self.learning.take().unwrap();
                self.bind(&key, &target);
                self.learned = Some((target, key));
                self.pending_learn = None;
            }
        }
        for (port, m, t) in std::mem::take(&mut self.queue) {
            if !self.only.is_empty() && port != self.only {
                continue;
            }
            let (kind, ch) = (m[0] & 0xF0, (m[0] & 0x0F) + 1);
            let (key, val, press) = match kind {
                0xB0 => (format!("cc:{ch}:{}", m[1]), Some(m[2] as f64 / 127.0), m[2] >= 64),
                0x90 if m[2] > 0 => (format!("note:{ch}:{}", m[1]), None, true),
                _ => continue, // note off, clock, etc.
            };
            // ---- a dump of every control (SEND ALL): one bindable button, not forty knob moves
            if val.is_some() {
                self.recent.retain(|(rt, _)| t.saturating_duration_since(*rt) <= DUMP_WINDOW);
                if !self.recent.iter().any(|(_, k)| *k == key) {
                    self.recent.push((t, key.clone()));
                }
                let in_dump = self.dump_until.is_some_and(|u| t <= u);
                // while learning, three controls at once is already no hand
                let need = if self.learning.is_some() { 3 } else { DUMP_CONTROLS };
                if !in_dump && self.recent.len() >= need && self.learn_t.map_or(true, |lt| t >= lt || self.learning.is_none()) {
                    self.dump_until = Some(t + Duration::from_millis(150));
                    self.last = control_label(DUMP);
                    if let Some(target) = self.learning.take() {
                        // undo a binding the dump's first message may have just made, then bind the dump itself
                        if let Some((lt, lk)) = self.learned.take() {
                            if lt == target {
                                self.bindings.remove(&lk);
                            }
                        }
                        self.bind(DUMP, &target);
                        self.learned = Some((target, DUMP.to_string()));
                        dump_fired = true;
                    } else if let Some(target) = self.bindings.get(DUMP).cloned() {
                        // the dump's first few messages were taken as knob moves: put those knobs back
                        for (ut, name, old) in self.undo.drain(..).rev() {
                            if t.saturating_duration_since(ut) <= DUMP_WINDOW {
                                p.set(&name, old);
                            }
                        }
                        match target.split_once(':') {
                            Some(("A", name)) => actions.push(name.to_string()),
                            Some(("T" | "P", name)) if p.k.contains_key(name) => p.set(name, if p.on(name) { 0.0 } else { 1.0 }),
                            Some(("B", "drift")) => p.drift = !p.drift,
                            Some(("B", "pixel")) => p.pixel = !p.pixel,
                            Some(("B", "freeze")) => p.freeze = !p.freeze,
                            _ => {}
                        }
                        dump_fired = true;
                    }
                }
                if self.dump_until.is_some_and(|u| t <= u) && self.bindings.contains_key(DUMP) {
                    self.values.insert(key.clone(), val.unwrap_or(0.0));
                    continue; // the dump is a button press: its knob positions are not applied
                }
            }
            self.last = control_label(&key) + &val.map_or(" pressed".to_string(), |_| format!(" = {}", m[2]));
            if let Some(target) = self.learning.clone() {
                if self.learn_t.is_some_and(|lt| t < lt) {
                    continue; // moved before the learn started: not this one
                }
                if val.is_some() {
                    // a knob: wait a moment before settling, in case it is the first message of a dump
                    self.pending_learn = Some((t, key.clone()));
                    continue;
                }
                self.bind(&key, &target);
                self.learned = Some((target, key));
                self.learning = None;
                continue;
            }
            let Some(target) = self.bindings.get(&key).cloned() else { continue };
            if let Some(v) = val {
                self.values.insert(key.clone(), v);
            }
            if self.latched.contains(&key) {
                // latched: wait for this control to reach zero
                if val.is_some_and(|v| v <= ZERO) {
                    self.latched.remove(&key);
                } else {
                    continue;
                }
            }
            let Some((tk, name)) = target.split_once(':') else { continue };
            let toggle = |p: &mut Patch| p.set(name, if p.on(name) { 0.0 } else { 1.0 });
            match tk {
                "P" if p.k.contains_key(name) => match val {
                    None => toggle(p),
                    Some(v) => {
                        self.undo.retain(|(ut, _, _)| t.saturating_duration_since(*ut) <= DUMP_WINDOW);
                        self.undo.push((t, name.to_string(), p.g(name)));
                        p.set(name, (v * 1000.0).round() / 1000.0)
                    }
                },
                "T" if p.k.contains_key(name) => {
                    if val.is_none() || press != p.on(name) {
                        toggle(p);
                    }
                }
                "B" => {
                    let cur = match name { "drift" => &mut p.drift, "pixel" => &mut p.pixel, "freeze" => &mut p.freeze, _ => continue };
                    *cur = if val.is_none() { !*cur } else { press };
                }
                "A" if press && is_action(name) => {
                    // a CC button acts once per press
                    if val.is_none() || !self.held.get(&key).copied().unwrap_or(false) {
                        actions.push(name.to_string());
                    }
                }
                _ => {}
            }
            if val.is_some() {
                self.held.insert(key, press);
            }
        }
        let _ = dump_fired;
        actions
    }

    /// Light each bound button whose target is on (a MIDI Mix lights its MUTE / REC ARM buttons this way).
    pub fn update_lights(&mut self, p: &Patch) {
        let want: Vec<(String, bool)> = self.bindings.iter().filter(|(c, _)| c.starts_with("note:")).map(|(c, t)| {
            let on = match t.split_once(':') {
                Some(("T" | "P", name)) => p.on(name),
                Some(("B", "drift")) => p.drift,
                Some(("B", "pixel")) => p.pixel,
                Some(("B", "freeze")) => p.freeze,
                _ => false,
            };
            (c.clone(), on)
        }).collect();
        for (c, on) in want {
            if self.leds.get(&c) != Some(&on) {
                self.light(&c, on);
            }
        }
    }
    /// A controller was (re)connected: send every light again.
    pub fn resend_lights(&mut self) {
        self.leds.clear();
    }
    fn light(&mut self, control: &str, on: bool) {
        let p: Vec<&str> = control.split(':').collect();
        if p.len() == 3 && p[0] == "note" {
            if let (Ok(ch), Ok(num)) = (p[1].parse::<u8>(), p[2].parse::<u8>()) {
                self.out.push([0x90 | (ch.saturating_sub(1) & 0x0F), num, if on { 127 } else { 0 }]);
            }
            self.leds.insert(control.to_string(), on);
        }
    }
    /// Messages to send to the controller (button lights).
    pub fn take_out(&mut self) -> Vec<[u8; 3]> {
        std::mem::take(&mut self.out)
    }
}

/// Turns a raw MIDI byte stream into 3-byte channel messages (handles running status; skips real-time bytes).
#[derive(Default)]
pub struct Parser {
    status: u8,
    data: Vec<u8>,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8], mut emit: impl FnMut([u8; 3])) {
        for &b in bytes {
            if b >= 0xF8 {
                continue; // clock, active sensing
            }
            if b & 0x80 != 0 {
                self.status = if b < 0xF0 { b } else { 0 };
                self.data.clear();
                continue;
            }
            if self.status == 0 {
                continue;
            }
            self.data.push(b);
            let need = if matches!(self.status & 0xF0, 0xC0 | 0xD0) { 1 } else { 2 };
            if self.data.len() == need {
                emit([self.status, self.data[0], if need == 2 { self.data[1] } else { 0 }]);
                self.data.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(n: u8, v: u8) -> [u8; 3] {
        [0xB0, n, v]
    }

    #[test]
    fn fader_button_and_action() {
        let (mut m, mut p) = (Midi::default(), Patch::default());
        m.bind("cc:1:19", "P:phaser");
        m.bind("note:1:3", "B:drift");
        m.bind("note:1:1", "A:kill");
        m.push("x", cc(19, 127));
        m.push("x", [0x90, 3, 127]);
        m.push("x", [0x90, 1, 127]);
        let acts = m.process(&mut p);
        assert_eq!(p.g("phaser"), 1.0);
        assert!(!p.drift);
        assert_eq!(acts, vec!["kill"]);
    }

    #[test]
    fn send_all_is_one_button() {
        let (mut m, mut p) = (Midi::default(), Patch::default());
        m.bind("cc:1:16", "P:skew_x");
        // learn: the dump arrives as a burst of different controls; it must not bind its first knob
        m.learn("A:kill");
        std::thread::sleep(Duration::from_millis(2));
        for n in 16..40 {
            m.push("x", cc(n, 64));
        }
        m.process(&mut p);
        assert_eq!(m.bindings.get(DUMP).map(String::as_str), Some("A:kill"));
        assert_eq!(m.bindings.get("cc:1:16").map(String::as_str), Some("P:skew_x"));
        assert!(m.learning.is_none());
        // pressing it later runs the action once and does not move any knob
        std::thread::sleep(Duration::from_millis(200));
        p.set("skew_x", 0.1);
        for n in 16..60 {
            m.push("x", cc(n, 127));
        }
        let acts = m.process(&mut p);
        assert_eq!(acts, vec!["kill"]);
        assert_eq!(p.g("skew_x"), 0.1);
        // a single knob still works as a knob, and learning one knob still binds it
        std::thread::sleep(Duration::from_millis(200));
        m.push("x", cc(16, 127));
        assert!(m.process(&mut p).is_empty());
        assert_eq!(p.g("skew_x"), 1.0);
        m.learn("P:phaser");
        std::thread::sleep(Duration::from_millis(2));
        m.push("x", cc(50, 30));
        m.process(&mut p);
        assert!(m.learning.is_some(), "a knob waits a moment in case a dump follows");
        std::thread::sleep(Duration::from_millis(60));
        m.process(&mut p);
        assert_eq!(m.bindings.get("cc:1:50").map(String::as_str), Some("P:phaser"));
    }

    #[test]
    fn latched_fader_waits_for_zero() {
        let (mut m, mut p) = (Midi::default(), Patch::default());
        m.bind("cc:1:19", "P:phaser");
        m.push("x", cc(19, 100));
        m.process(&mut p);
        p.kill();
        m.latch(&["P:phaser".to_string()].into());
        m.push("x", cc(19, 90));
        m.process(&mut p);
        assert_eq!(p.g("phaser"), 0.0);
        m.push("x", cc(19, 1));
        m.push("x", cc(19, 64));
        m.process(&mut p);
        assert!((p.g("phaser") - 64.0 / 127.0).abs() < 0.01);
    }

    #[test]
    fn inbox_hands_bytes_over_without_the_app() {
        static INBOX: Inbox = Inbox::new();
        let (mut m, mut p) = (Midi::default(), Patch::default());
        m.bind("cc:1:16", "P:phaser");
        m.bind("note:1:1", "B:drift");
        // the MIDI thread's side: pieces of byte streams from two controllers, one of them using running status
        // and cut in the middle of a message
        let before = p.drift;
        INBOX.push("a", &[0xB0, 16, 127, 16]);
        INBOX.push("b", &[0x90, 1, 127]);
        INBOX.push("a", &[64, 0xF8]);
        assert!(m.queue.is_empty(), "nothing reaches the app until it asks");
        // the renderer's side, once a frame
        std::thread::sleep(Duration::from_millis(200)); // (a lone knob is held back a moment in case it starts a dump)
        m.drain(&INBOX);
        assert_eq!(m.queue.iter().map(|q| (q.0.as_str(), q.1)).collect::<Vec<_>>(),
                   vec![("a", [0xB0, 16, 127]), ("b", [0x90, 1, 127]), ("a", [0xB0, 16, 64])]);
        assert!(m.queue.windows(2).all(|w| w[0].2 <= w[1].2), "messages keep the time their bytes arrived");
        m.process(&mut p);
        assert!((p.g("phaser") - 64.0 / 127.0).abs() < 0.01);
        assert_eq!(p.drift, !before);
        m.drain(&INBOX);
        assert!(m.queue.is_empty(), "taken once");
        // a renderer that has stopped does not let the inbox grow without end
        for k in 0..Inbox::MOST + 50 {
            INBOX.push("a", &[0xB0, 16, (k % 128) as u8]);
        }
        assert_eq!(INBOX.take().len(), Inbox::MOST);
    }

    #[test]
    fn only_the_offered_actions_can_be_bound() {
        let (mut m, mut p) = (Midi::default(), Patch::default());
        // a bindings file from somewhere else, naming commands the controls never offer for binding
        m.from_json(&serde_json::json!({"bindings": {
            "note:1:1": "A:kill", "note:1:2": "A:scene_delete:show", "note:1:3": "A:scene_save:show", "note:1:4": "X:whatever",
            "cc:1:16": "P:phaser", "note:1:5": "T:phaser", "note:1:6": "B:drift", "note:1:7": "A:"}}));
        let mut kept: Vec<&str> = m.bindings.values().map(String::as_str).collect();
        kept.sort();
        assert_eq!(kept, vec!["A:kill", "B:drift", "P:phaser", "T:phaser"]);
        // and one that got in another way still does nothing when its button is pressed
        m.bind("note:1:9", "A:scene_delete:show");
        m.push("x", [0x90, 9, 127]);
        m.push("x", [0x90, 1, 127]);
        assert_eq!(m.process(&mut p), vec!["kill"]);
    }

    #[test]
    fn learn_ignores_earlier_moves() {
        let (mut m, mut p) = (Midi::default(), Patch::default());
        m.push("x", cc(16, 40));
        std::thread::sleep(std::time::Duration::from_millis(2));
        m.learn("P:phaser");
        std::thread::sleep(std::time::Duration::from_millis(2));
        m.push("x", cc(19, 10));
        m.process(&mut p);
        std::thread::sleep(Duration::from_millis(60));
        m.process(&mut p);
        assert_eq!(m.bindings.get("cc:1:19").map(String::as_str), Some("P:phaser"));
        assert!(!m.bindings.contains_key("cc:1:16"));
    }

    #[test]
    fn parser_handles_running_status_and_realtime() {
        let mut got = Vec::new();
        let mut p = Parser::default();
        p.feed(&[0xB0, 19, 64, 0xF8, 20, 65, 0x90, 3], |m| got.push(m));
        p.feed(&[127, 0xC0, 5], |m| got.push(m));
        assert_eq!(got, vec![[0xB0, 19, 64], [0xB0, 20, 65], [0x90, 3, 127], [0xC0, 5, 0]]);
    }
}
