//! Break H.264 video for real: frames go into an ffmpeg encoder, the compressed stream is edited on the way
//! out, and a second ffmpeg decodes whatever is left. Keyframes are thrown away and/or motion frames are sent
//! several times (datamosh): the rule is bummycore::mosh, shared with the phones' built-in H.264 stage.
//! (JPEG BYTE CORRUPTION is in the shared core too: bummycore::jpeg.)
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

use bummycore::app::FrameStage;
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
        // Start at once: no looking through seconds of input first. (Not "-fflags nobuffer": that throws away what
        // ffmpeg read while it looked, which is the stream's first keyframe. The decoder then paints motion onto
        // grey until the next keyframe, and FFmpeg 6.0 loses the picture altogether.)
        let head = s(&["-hide_banner", "-loglevel", "error", "-nostdin", "-probesize", "32", "-analyzeduration", "0"]);
        let raw = s(&["-f", "rawvideo", "-pix_fmt", pix, "-s", &format!("{w}x{h}"), "-r", "60", "-i", "-"]);
        // 4:2:0 said outright, like the phones' codec and nearly all H.264 video. Left to itself ffmpeg picks 4:4:4
        // or 4:2:2 from the input, and one ffmpeg that ships in a package (FFmpeg 6.0, Apple silicon) then gives
        // back a flat grey picture.
        let enc_tail = s(&["-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "ultrafast", "-tune", "zerolatency", "-bf", "0", "-g", &setting.to_string(),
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

impl FrameStage for CodecStage {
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

/// The H.264 effects' whole path with this machine's ffmpeg: pictures in, the compressed stream edited,
/// pictures out. First with the stream untouched (the picture that comes back must be the one that went in),
/// then with every keyframe after the first thrown away and every motion frame sent three times (pictures
/// must keep coming: the decoder has to live through it).
pub fn selftest() -> Result<String, String> {
    use std::time::{Duration, Instant};
    const WANT: usize = 24;
    let (w, h) = (320u32, 180u32);
    let frames = bummycore::selftest::test_frames(w, h, 48);
    // the mean brightness of every 16x16 block: what compression keeps
    let blocks = |f: &[u8]| -> Vec<f32> {
        let (bw, bh) = ((w / 16) as usize, (h / 16) as usize);
        let mut sum = vec![0u32; bw * bh];
        for y in 0..bh * 16 {
            for x in 0..bw * 16 {
                let i = (y * w as usize + x) * 4;
                sum[(y / 16) * bw + x / 16] += f[i] as u32 + f[i + 1] as u32 + f[i + 2] as u32;
            }
        }
        sum.iter().map(|&s| s as f32 / (256.0 * 3.0)).collect()
    };
    // (the first picture that came back, the last one, seconds until the first)
    let run = |what: &str, gap: i64, knobs: Knobs| -> Result<(Vec<u8>, Vec<u8>, f32), String> {
        let stage = CodecStage::start(w, h, false, gap, knobs).ok_or("ffmpeg did not start")?;
        let (mut got, mut first, mut last, mut wait, t) = (0, Vec::new(), Vec::new(), 0.0, Instant::now());
        for k in 0.. {
            if got >= WANT {
                break;
            }
            if t.elapsed() > Duration::from_secs(120) {
                return Err(format!("{what}: only {got} of {WANT} pictures came back in two minutes"));
            }
            stage.push(frames[k % frames.len()].clone());
            std::thread::sleep(Duration::from_millis(16));
            if let Some(f) = stage.latest() {
                if got == 0 {
                    (first, wait) = (f.clone(), t.elapsed().as_secs_f32());
                }
                got += 1;
                last = f;
            }
        }
        if last.len() != (w * h * 4) as usize {
            return Err(format!("{what}: a picture of {} bytes came back", last.len()));
        }
        Ok((first, last, wait))
    };
    // how far a picture is from the nearest picture that went in
    let off = |picture: &[u8]| {
        let got = blocks(picture);
        frames.iter().map(|f| blocks(f).iter().zip(&got).map(|(a, b)| (a - b).abs()).sum::<f32>() / got.len() as f32).fold(f32::MAX, f32::min)
    };
    let (first, last, wait) = run("untouched stream", 30, Knobs { drop: 0.0, rep: 0.0, rep_x: 0.0 })?;
    // the very first picture counts too: the stream's first keyframe must reach the decoder
    for (which, picture) in [("first", &first), ("last", &last)] {
        let d = off(picture);
        if d > 4.0 {
            let b = blocks(picture);
            let (lo, hi) = b.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            return Err(format!("the untouched stream's {which} picture came back as another picture (off by {d:.1} of 255; its blocks' brightness runs from {lo:.0} to {hi:.0})"));
        }
    }
    let (_, moshed, _) = run("edited stream", 10, Knobs { drop: 1.0, rep: 1.0, rep_x: 1.0 / 6.0 })?;
    if moshed.chunks(4).all(|p| p[0] == moshed[0] && p[1] == moshed[1] && p[2] == moshed[2]) {
        return Err("the edited stream decodes to a flat picture".into());
    }
    Ok(format!("{WANT} pictures through ffmpeg untouched (the first after {wait:.1} s, off by {:.1} of 255), {WANT} with keyframes dropped and motion frames repeated", off(&last)))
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

#[cfg(test)]
mod tests {
    #[test]
    fn h264_effects_work_with_this_ffmpeg() {
        if !crate::source::have_ffmpeg() {
            println!("skipped: no ffmpeg on this machine");
            return;
        }
        println!("{}", super::selftest().expect("H.264 effects"));
    }
}
