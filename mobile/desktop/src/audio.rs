//! Sound in and out, mono float32 at 48 kHz.
//! Linux: PipeWire/PulseAudio (parec / pacat), which also offers "what's playing" monitor sources.
//! macOS / Windows: cpal (CoreAudio / WASAPI).
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 48000;

/// Keeps the last `n` samples and a smoothed loudness (0..1, auto-gained).
pub struct Ring {
    buf: Vec<f32>,
    peak: f32,
    raw_level: f32,
    level: f32,
}

impl Ring {
    fn new(n: usize) -> Self {
        Ring { buf: vec![0.0; n], peak: 0.05, raw_level: 0.0, level: 0.0 }
    }
    fn push(&mut self, x: &[f32]) {
        if x.is_empty() {
            return;
        }
        let n = self.buf.len();
        let x = &x[x.len().saturating_sub(n)..];
        self.buf.rotate_left(x.len());
        self.buf[n - x.len()..].copy_from_slice(x);
        let rms = (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        self.peak = (self.peak * 0.9995).max(rms).max(0.01);
        self.raw_level = (rms / self.peak).min(1.0);
    }
}

pub struct AudioIn {
    pub device: String,
    ring: Arc<Mutex<Ring>>,
    _imp: imp::In,
}

impl AudioIn {
    pub fn open(device: &str, n: usize) -> Option<Self> {
        let ring = Arc::new(Mutex::new(Ring::new(n)));
        let r2 = ring.clone();
        let imp = imp::In::open(device, Box::new(move |x: &[f32]| r2.lock().unwrap().push(x)))?;
        Some(AudioIn { device: device.to_string(), ring, _imp: imp })
    }
    pub fn samples(&self) -> Vec<f32> {
        self.ring.lock().unwrap().buf.clone()
    }
    /// Loudness 0..1 with a decay set by smoothing (0 = instant, 1 = slow).
    pub fn loudness(&self, smoothing: f32) -> f32 {
        let mut r = self.ring.lock().unwrap();
        let k = 0.05 + 0.9 * (1.0 - smoothing);
        r.level += (r.raw_level - r.level) * k;
        r.level
    }
}

/// Plays samples on the default output. Never blocks the caller: if the sound card falls behind, blocks are dropped.
pub struct AudioOut {
    imp: imp::Out,
}

impl AudioOut {
    pub fn open() -> Option<Self> {
        Some(AudioOut { imp: imp::Out::open()? })
    }
    pub fn write(&self, samples: &[f32]) {
        let clean: Vec<f32> = samples.iter().map(|v| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 }).collect();
        self.imp.write(clean);
    }
}

pub use imp::sources;

#[cfg(target_os = "linux")]
mod imp {
    use super::RATE;
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{sync_channel, SyncSender};

    /// (label, name) of capture sources, including sinks' monitors (what's playing).
    pub fn sources() -> Vec<(String, String)> {
        let out = Command::new("pactl").args(["list", "short", "sources"]).stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        out.lines().filter_map(|l| l.split('\t').nth(1)).map(|name| {
            let label = name.replace("alsa_input.", "").replace("alsa_output.", "").replace("alsa_loopback_device.", "");
            (label.chars().take(60).collect(), name.to_string())
        }).collect()
    }

    pub struct In(Child);
    impl In {
        pub fn open(device: &str, mut push: Box<dyn FnMut(&[f32]) + Send>) -> Option<Self> {
            let mut cmd = Command::new("parec");
            cmd.args(["--format=float32le", &format!("--rate={RATE}"), "--channels=1", "--latency-msec=10", "--raw"]);
            if !device.is_empty() {
                cmd.arg(format!("--device={device}"));
            }
            let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
            let mut out = child.stdout.take()?;
            std::thread::spawn(move || {
                let mut raw = [0u8; 1024];
                while let Ok(n) = out.read(&mut raw) {
                    if n == 0 {
                        break;
                    }
                    let x: Vec<f32> = raw[..n - n % 4].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
                    push(&x);
                }
            });
            Some(In(child))
        }
    }
    impl Drop for In {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub struct Out(Child, SyncSender<Vec<f32>>);
    impl Out {
        pub fn open() -> Option<Self> {
            let mut child = Command::new("pacat")
                .args(["--playback", "--format=float32le", &format!("--rate={RATE}"), "--channels=1", "--latency-msec=30", "--raw"])
                .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
            let mut pipe = child.stdin.take()?;
            let (tx, rx) = sync_channel::<Vec<f32>>(6);
            std::thread::spawn(move || {
                while let Ok(block) = rx.recv() {
                    let bytes: Vec<u8> = block.iter().flat_map(|v| v.to_le_bytes()).collect();
                    if pipe.write_all(&bytes).is_err() {
                        break;
                    }
                }
            });
            Some(Out(child, tx))
        }
        pub fn write(&self, block: Vec<f32>) {
            let _ = self.1.try_send(block);
        }
    }
    impl Drop for Out {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::RATE;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    fn name(d: &cpal::Device) -> Option<String> {
        d.description().ok().map(|x| x.name().to_string())
    }

    pub fn sources() -> Vec<(String, String)> {
        cpal::default_host().input_devices().map(|d| d.filter_map(|d| name(&d)).map(|n| (n.clone(), n)).collect()).unwrap_or_default()
    }

    // cpal streams are not Send on every platform: each lives on its own thread, which exits when `_stop` drops
    pub struct In {
        _stop: std::sync::mpsc::Sender<()>,
    }
    impl In {
        pub fn open(device: &str, mut push: Box<dyn FnMut(&[f32]) + Send>) -> Option<Self> {
            let (stop, wait) = std::sync::mpsc::channel::<()>();
            let (ok_tx, ok_rx) = std::sync::mpsc::channel();
            let device = device.to_string();
            std::thread::spawn(move || {
                let host = cpal::default_host();
                let dev = host.input_devices().ok().and_then(|mut d| d.find(|x| name(x).is_some_and(|n| n == device))).or_else(|| host.default_input_device());
                let stream = dev.and_then(|dev| {
                    let cfg = dev.default_input_config().ok()?;
                    let (ch, rate) = (cfg.channels() as usize, cfg.sample_rate() as f32);
                    let step = rate / RATE as f32;
                    let mut pos = 0f32;
                    dev.build_input_stream(cfg.config(), move |data: &[f32], _: &cpal::InputCallbackInfo| {
                        // first channel, resampled to 48 kHz by picking the nearest sample
                        let frames = data.len() / ch.max(1);
                        let mut x = Vec::with_capacity(frames);
                        while (pos as usize) < frames {
                            x.push(data[pos as usize * ch]);
                            pos += step;
                        }
                        pos -= frames as f32;
                        push(&x);
                    }, |_| {}, None).ok()
                });
                let _ = ok_tx.send(stream.as_ref().is_some_and(|s| s.play().is_ok()));
                let _ = wait.recv(); // keeps the stream alive until the owner drops
                drop(stream);
            });
            ok_rx.recv().ok().filter(|ok| *ok).map(|_| In { _stop: stop })
        }
    }

    pub struct Out {
        queue: Arc<Mutex<VecDeque<f32>>>,
        _stop: std::sync::mpsc::Sender<()>,
    }
    impl Out {
        pub fn open() -> Option<Self> {
            let queue = Arc::new(Mutex::new(VecDeque::<f32>::new()));
            let (stop, wait) = std::sync::mpsc::channel::<()>();
            let (ok_tx, ok_rx) = std::sync::mpsc::channel();
            let q2 = queue.clone();
            std::thread::spawn(move || {
                let stream = cpal::default_host().default_output_device().and_then(|dev| {
                    let cfg = dev.default_output_config().ok()?;
                    let (ch, step) = (cfg.channels() as usize, RATE as f32 / cfg.sample_rate() as f32);
                    let (mut pos, mut cur) = (0f32, 0f32);
                    dev.build_output_stream(cfg.config(), move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        let mut q = q2.lock().unwrap();
                        for frame in data.chunks_mut(ch.max(1)) {
                            pos += step;
                            while pos >= 1.0 {
                                cur = q.pop_front().unwrap_or(0.0);
                                pos -= 1.0;
                            }
                            frame.fill(cur);
                        }
                    }, |_| {}, None).ok()
                });
                let _ = ok_tx.send(stream.as_ref().is_some_and(|s| s.play().is_ok()));
                let _ = wait.recv();
                drop(stream);
            });
            ok_rx.recv().ok().filter(|ok| *ok).map(|_| Out { queue, _stop: stop })
        }
        pub fn write(&self, block: Vec<f32>) {
            let mut q = self.queue.lock().unwrap();
            if q.len() < 6 * 800 {
                q.extend(block);
            }
        }
    }
}
