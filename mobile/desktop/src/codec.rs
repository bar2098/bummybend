//! Corrupt compressed video for real: frames go into an ffmpeg encoder, the compressed bytes are damaged on
//! the way out, and a second ffmpeg decodes whatever is left.
//!
//! JPEG:  bytes inside each JPEG's compressed image data (after the SOS marker) are overwritten.
//! H.264: keyframes are thrown away and/or motion frames are sent several times (datamosh).
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

use crate::source::ffmpeg;

/// The knob values the mangling thread reads live.
#[derive(Clone, Copy, Default)]
pub struct Knobs {
    pub jpeg: f64,
    pub h264drop: f64,
    pub h264rep: f64,
    pub h264rep_x: f64,
}

pub struct CodecStage {
    /// JPEG quality or H.264 keyframe gap this stage was started with (restart it when the knob moves)
    pub setting: i64,
    pub knobs: Arc<Mutex<Knobs>>,
    input: SyncSender<Vec<u8>>,
    frame: Arc<Mutex<Option<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    procs: Vec<Child>,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

pub fn jpeg_quality(jpeg_x: f64) -> i64 {
    2 + ((1.0 - jpeg_x) * 29.0).round_ties_even() as i64
}
pub fn h264_gap(drop_x: f64) -> i64 {
    10 + (drop_x * 290.0).round_ties_even() as i64
}

impl CodecStage {
    pub fn start(jpeg: bool, w: u32, h: u32, yuv: bool, setting: i64, knobs: Knobs) -> Option<Self> {
        let pix = if yuv { "yuyv422" } else { "rgba" };
        let size = (w * h * if yuv { 2 } else { 4 }) as usize;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let head = s(&["-hide_banner", "-loglevel", "error", "-nostdin", "-fflags", "nobuffer"]);
        let raw = s(&["-f", "rawvideo", "-pix_fmt", pix, "-s", &format!("{w}x{h}"), "-r", "60", "-i", "-"]);
        let (enc_tail, dec_head) = if jpeg {
            (s(&["-c:v", "mjpeg", "-q:v", &setting.to_string(), "-f", "mjpeg", "-"]), s(&["-err_detect", "ignore_err", "-f", "mjpeg", "-i", "-"]))
        } else {
            (s(&["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-bf", "0", "-g", &setting.to_string(),
                 "-x264-params", &format!("aud=1:scenecut=0:keyint={setting}:min-keyint={setting}"), "-f", "h264", "-"]),
             s(&["-flags2", "+showall", "-err_detect", "ignore_err", "-f", "h264", "-i", "-"]))
        };
        let dec_tail = s(&["-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", pix, "-"]);
        let spawn = |args: Vec<String>| {
            let mut c = Command::new(ffmpeg());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(0x0800_0000);
            }
            c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()
        };
        let mut enc = spawn([head.clone(), raw, enc_tail].concat())?;
        let mut dec = spawn([head, dec_head, dec_tail].concat())?;
        let (mut enc_in, mut enc_out) = (enc.stdin.take()?, enc.stdout.take()?);
        let (dec_in, mut dec_out) = (dec.stdin.take()?, dec.stdout.take()?);
        let stop = Arc::new(AtomicBool::new(false));
        let knobs = Arc::new(Mutex::new(knobs));
        let frame = Arc::new(Mutex::new(None));

        // frames in (newest wins: the encoder is never fed a backlog)
        let (input, rx) = sync_channel::<Vec<u8>>(1);
        std::thread::spawn(move || {
            while let Ok(f) = rx.recv() {
                if enc_in.write_all(&f).is_err() {
                    break;
                }
            }
        });
        // compressed bytes: damage them
        let (k2, st2) = (knobs.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut m = Mangler { out: dec_in, rng: Rng(0x9E37_79B9_7F4A_7C15), knobs: k2, first_idr: true };
            let (mut buf, mut chunk) = (Vec::<u8>::new(), vec![0u8; 1 << 16]);
            while !st2.load(Ordering::Relaxed) {
                match enc_out.read(&mut chunk) {
                    Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                    _ => break,
                }
                let keep = if jpeg { m.jpegs(&buf) } else { m.h264(&buf) };
                buf.drain(..keep.min(buf.len()));
            }
        });
        // decoded frames out
        let f2 = frame.clone();
        std::thread::spawn(move || loop {
            let mut buf = vec![0u8; size];
            if dec_out.read_exact(&mut buf).is_err() {
                break;
            }
            *f2.lock().unwrap() = Some(buf);
        });
        Some(CodecStage { setting, knobs, input, frame, stop, procs: vec![enc, dec] })
    }

    pub fn push(&self, frame: Vec<u8>) {
        let _ = self.input.try_send(frame);
    }
    pub fn latest(&self) -> Option<Vec<u8>> {
        self.frame.lock().unwrap().take()
    }
}

impl Drop for CodecStage {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for p in &mut self.procs {
            let _ = p.kill();
            let _ = p.wait();
        }
    }
}

struct Mangler {
    out: ChildStdin,
    rng: Rng,
    knobs: Arc<Mutex<Knobs>>,
    first_idr: bool,
}

impl Mangler {
    /// Handle every complete JPEG in `buf`; returns how many bytes were used up.
    fn jpegs(&mut self, buf: &[u8]) -> usize {
        let mut at = 0;
        loop {
            let Some(s) = find(buf, &[0xFF, 0xD8], at) else { return buf.len() };
            let Some(e) = find(buf, &[0xFF, 0xD9], s + 2) else { return s };
            let mut jpg = buf[s..e + 2].to_vec();
            self.corrupt_jpeg(&mut jpg);
            let _ = self.out.write_all(&jpg);
            at = e + 2;
        }
    }

    pub fn corrupt_jpeg(&mut self, jpg: &mut [u8]) {
        let a = self.knobs.lock().unwrap().jpeg;
        let Some(sos) = find(jpg, &[0xFF, 0xDA], 0) else { return };
        if a <= 0.0 || sos + 4 >= jpg.len() {
            return;
        }
        let start = sos + 2 + (((jpg[sos + 2] as usize) << 8) | jpg[sos + 3] as usize); // skip the SOS header
        let end = jpg.len() - 2;
        if end < start + 16 {
            return;
        }
        for _ in 0..1 + (a * a * 80.0).round_ties_even() as usize {
            let k = start + self.rng.below(end - start);
            if jpg[k - 1] == 0xFF || jpg[k] == 0xFF {
                continue; // keep markers and stuffed bytes intact
            }
            jpg[k] = self.rng.below(255) as u8;
        }
    }

    /// Split the Annex B stream into access units (each begins with an AUD NAL) and edit them.
    fn h264(&mut self, buf: &[u8]) -> usize {
        const AUD: [u8; 5] = [0, 0, 0, 1, 9];
        let mut at = 0;
        loop {
            let Some(s) = find(buf, &AUD, at) else { return at };
            let Some(e) = find(buf, &AUD, s + 5) else { return s };
            self.edit_au(&buf[s..e]);
            at = e;
        }
    }

    fn edit_au(&mut self, au: &[u8]) {
        let k = *self.knobs.lock().unwrap();
        let (mut idr, mut slice, mut i) = (false, false, 0);
        while let Some(p) = find(au, &[0, 0, 1], i) {
            if p + 3 >= au.len() {
                break;
            }
            match au[p + 3] & 0x1F {
                5 => idr = true,
                1 => slice = true,
                _ => {}
            }
            i = p + 3;
        }
        if idr {
            // keyframe: the first one always goes through, later ones may be thrown away
            if !std::mem::take(&mut self.first_idr) && self.rng.chance(k.h264drop) {
                return;
            }
            let _ = self.out.write_all(au);
            return;
        }
        let reps = if slice && self.rng.chance(k.h264rep) { 2 + (k.h264rep_x * 6.0).round_ties_even() as usize } else { 1 };
        for _ in 0..reps {
            let _ = self.out.write_all(au);
        }
    }
}
