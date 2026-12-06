//! Break H.264 video for real: frames go into an ffmpeg encoder, the compressed stream is edited on the way
//! out, and a second ffmpeg decodes whatever is left. Keyframes are thrown away and/or motion frames are sent
//! several times (datamosh): the rule is bummycore::mosh, shared with the phones' built-in H.264 stage.
//! (JPEG BYTE CORRUPTION is in the shared core too: bummycore::jpeg.)
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

use bummycore::mosh::{Knobs, Mosh};

use crate::source::ffmpeg;

pub struct CodecStage {
    pub knobs: Arc<Mutex<Knobs>>,
    input: SyncSender<Vec<u8>>,
    frame: Arc<Mutex<Option<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
    procs: Vec<Child>,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= hay.len() {
        return None;
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

impl CodecStage {
    pub fn start(w: u32, h: u32, yuv: bool, setting: i64, knobs: Knobs) -> Option<Self> {
        let pix = if yuv { "yuyv422" } else { "rgba" };
        let size = (w * h * if yuv { 2 } else { 4 }) as usize;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let head = s(&["-hide_banner", "-loglevel", "error", "-nostdin", "-fflags", "nobuffer"]);
        let raw = s(&["-f", "rawvideo", "-pix_fmt", pix, "-s", &format!("{w}x{h}"), "-r", "60", "-i", "-"]);
        let enc_tail = s(&["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-bf", "0", "-g", &setting.to_string(),
                           "-x264-params", &format!("aud=1:scenecut=0:keyint={setting}:min-keyint={setting}"), "-f", "h264", "-"]);
        let dec_head = s(&["-flags2", "+showall", "-err_detect", "ignore_err", "-f", "h264", "-i", "-"]);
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
            let mut m = Mangler { out: dec_in, mosh: Mosh::default(), knobs: k2 };
            let (mut buf, mut chunk) = (Vec::<u8>::new(), vec![0u8; 1 << 16]);
            while !st2.load(Ordering::Relaxed) {
                match enc_out.read(&mut chunk) {
                    Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                    _ => break,
                }
                let keep = m.h264(&buf);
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
        Some(CodecStage { knobs, input, frame, stop, procs: vec![enc, dec] })
    }
}

impl bummycore::app::FrameStage for CodecStage {
    fn push(&self, frame: Vec<u8>) {
        let _ = self.input.try_send(frame);
    }
    fn latest(&self) -> Option<Vec<u8>> {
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
    mosh: Mosh,
    knobs: Arc<Mutex<Knobs>>,
}

impl Mangler {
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
        // which units reach the decoder, and how often, is the same rule on every platform
        for _ in 0..self.mosh.copies(idr, slice, k) {
            let _ = self.out.write_all(au);
        }
    }
}
