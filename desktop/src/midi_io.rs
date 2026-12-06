//! MIDI controllers on desktop: every connected input is opened (and its output, for button lights), and
//! plugging / unplugging is noticed. Linux reads the kernel's raw MIDI devices directly (nothing to install);
//! macOS and Windows go through midir (CoreMIDI / WinMM).
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub struct MidiIo {
    pub rx: Receiver<(String, [u8; 3])>,
    out: Sender<[u8; 3]>,
    ports: Arc<Mutex<Vec<String>>>,
}

impl MidiIo {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        let (out, out_rx) = channel();
        let ports = Arc::new(Mutex::new(Vec::new()));
        let p2 = ports.clone();
        std::thread::spawn(move || imp::watch(tx, out_rx, p2));
        MidiIo { rx, out, ports }
    }
    pub fn ports(&self) -> Vec<String> {
        self.ports.lock().unwrap().clone()
    }
    pub fn send(&self, msg: [u8; 3]) {
        let _ = self.out.send(msg);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use bummycore::midi::Parser;
    use std::collections::HashMap;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};

    fn devices() -> Vec<(String, String)> {
        // "/proc/asound/cards":  " 3 [Mix            ]: USB-Audio - MIDI Mix"
        let cards = std::fs::read_to_string("/proc/asound/cards").unwrap_or_default();
        let name_of = |card: u32| cards.lines().find(|l| l.trim_start().starts_with(&format!("{card} [")))
            .and_then(|l| l.split(" - ").nth(1)).map(|s| s.trim().to_string()).unwrap_or(format!("MIDI {card}"));
        let mut out = Vec::new();
        for e in std::fs::read_dir("/dev/snd").into_iter().flatten().flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            if let Some(rest) = f.strip_prefix("midiC") {
                if let Some((c, d)) = rest.split_once('D') {
                    if let Ok(card) = c.parse::<u32>() {
                        let name = name_of(card);
                        out.push((if d == "0" { name } else { format!("{name} {d}") }, format!("/dev/snd/{f}")));
                    }
                }
            }
        }
        out.sort();
        out
    }

    pub fn watch(tx: Sender<(String, [u8; 3])>, out_rx: Receiver<[u8; 3]>, ports: Arc<Mutex<Vec<String>>>) {
        let open: Arc<Mutex<HashMap<String, Option<File>>>> = Arc::new(Mutex::new(HashMap::new()));
        loop {
            for (name, path) in devices() {
                if open.lock().unwrap().contains_key(&path) {
                    continue;
                }
                let Ok(mut input) = File::open(&path) else { continue };
                let output = OpenOptions::new().write(true).open(&path).ok();
                open.lock().unwrap().insert(path.clone(), output);
                ports.lock().unwrap().push(name.clone());
                let (tx, open2, ports2) = (tx.clone(), open.clone(), ports.clone());
                std::thread::spawn(move || {
                    let (mut parser, mut buf) = (Parser::default(), [0u8; 256]);
                    while let Ok(n) = input.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        parser.feed(&buf[..n], |m| {
                            let _ = tx.send((name.clone(), m));
                        });
                    }
                    open2.lock().unwrap().remove(&path); // unplugged
                    ports2.lock().unwrap().retain(|p| *p != name);
                });
            }
            let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while let Ok(msg) = out_rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                for f in open.lock().unwrap().values_mut().flatten() {
                    let _ = f.write_all(&msg);
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    use std::collections::HashMap;

    pub fn watch(tx: Sender<(String, [u8; 3])>, out_rx: Receiver<[u8; 3]>, ports: Arc<Mutex<Vec<String>>>) {
        let mut ins: HashMap<String, midir::MidiInputConnection<()>> = HashMap::new();
        let mut outs: HashMap<String, midir::MidiOutputConnection> = HashMap::new();
        loop {
            if let Ok(probe) = midir::MidiInput::new("bummybend") {
                let names: Vec<String> = probe.ports().iter().filter_map(|p| probe.port_name(p).ok()).collect();
                ins.retain(|n, _| names.contains(n));
                outs.retain(|n, _| names.contains(n));
                for name in &names {
                    if ins.contains_key(name) {
                        continue;
                    }
                    let Ok(mut input) = midir::MidiInput::new("bummybend") else { continue };
                    input.ignore(midir::Ignore::All);
                    let Some(port) = input.ports().into_iter().find(|p| input.port_name(p).ok().as_ref() == Some(name)) else { continue };
                    let (tx, n2) = (tx.clone(), name.clone());
                    let conn = input.connect(&port, "bummybend-in", move |_, msg, _| {
                        if msg.len() >= 2 && msg[0] < 0xF0 {
                            let _ = tx.send((n2.clone(), [msg[0], msg[1], msg.get(2).copied().unwrap_or(0)]));
                        }
                    }, ());
                    if let Ok(c) = conn {
                        ins.insert(name.clone(), c);
                    }
                    if let Ok(output) = midir::MidiOutput::new("bummybend") {
                        let found = output.ports().into_iter().find(|p| output.port_name(p).is_ok_and(|n| n == *name || n.split(':').next() == name.split(':').next()));
                        if let Some(p) = found {
                            if let Ok(c) = output.connect(&p, "bummybend-out") {
                                outs.insert(name.clone(), c);
                            }
                        }
                    }
                }
                *ports.lock().unwrap() = ins.keys().cloned().collect();
            }
            let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            while let Ok(msg) = out_rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                for c in outs.values_mut() {
                    let _ = c.send(&msg);
                }
            }
        }
    }
}
