//! Video in on desktop: a capture card or a looping video file played in real time, via ffmpeg.
//! Frames come out as RGBA (W*H*4 bytes) or, in YUV mode, packed YUYV 4:2:2 (W*H*2 bytes).
//! Capture devices: V4L2 on Linux (/dev/videoN), AVFoundation on macOS, DirectShow on Windows.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use bummycore::ui::Source as Entry;

const VIDEO_EXT: [&str; 6] = ["mp4", "mkv", "mov", "webm", "avi", "m4v"];
/// Capture chips whose advertised 1080p60 is really 30 real frames padded with empty ones.
const FAKE_1080P60: [(&str, &str); 1] = [("534d", "2109")]; // MacroSilicon MS2109 (USB 2.0)

/// The ffmpeg to run. Packaged builds ship one next to the app. On Linux the system's ffmpeg comes first (it
/// may have hardware decoding), with the bundled one as the fallback; on macOS and Windows the bundled one
/// comes first. An app started from an icon gets the system's bare PATH, so the folders package managers
/// install into are looked at as well. The current folder is never searched.
pub fn ffmpeg() -> PathBuf {
    let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let bundled = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
        .and_then(|dir| [dir.join(exe), dir.join("../Resources").join(exe)].into_iter().find(|c| c.is_file()));
    let on_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).filter(|d| d.is_absolute()).map(|d| d.join(exe)).find(|c| c.is_file())
    });
    let usual = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/usr/bin"].iter()
        .filter(|_| !cfg!(windows)).map(|d| Path::new(d).join(exe)).find(|c| c.is_file());
    let (first, second) = if cfg!(target_os = "linux") { (on_path, bundled) } else { (bundled, on_path) };
    first.or(second).or(usual).unwrap_or_else(|| PathBuf::from(exe))
}

/// Whether that ffmpeg answers at all (asked once). Without it there are no cameras, capture cards or videos.
pub fn have_ffmpeg() -> bool {
    static HAVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAVE.get_or_init(|| quiet(&mut Command::new(ffmpeg())).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()))
}

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    cmd.stdin(Stdio::null())
}

fn run(cmd: &mut Command) -> (String, String) {
    match quiet(cmd).output() {
        Ok(o) => (String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into()),
        Err(_) => (String::new(), String::new()),
    }
}

pub fn is_live(target: &str) -> bool {
    target.starts_with("/dev/") || target.starts_with("avfoundation:") || target.starts_with("dshow:")
}

/// (format, width, height, fps) a V4L2 device offers, e.g. ("mjpeg", 1280, 720, 60).
fn v4l2_modes(dev: &str) -> Vec<(String, u32, u32, u32)> {
    let (out, _) = run(Command::new("v4l2-ctl").args(["-d", dev, "--list-formats-ext"]));
    let (mut modes, mut fmt, mut size) = (Vec::new(), String::new(), (0, 0));
    for line in out.lines() {
        if line.contains('[') {
            if let Some(f) = line.split('\'').nth(1) {
                fmt = match f { "MJPG" => "mjpeg".into(), "YUYV" => "yuyv422".into(), "NV12" => "nv12".into(), o => o.to_lowercase() };
            }
        }
        if let Some(s) = line.split("Size: Discrete ").nth(1) {
            let mut it = s.trim().split('x').filter_map(|v| v.parse().ok());
            size = (it.next().unwrap_or(0), it.next().unwrap_or(0));
        }
        if let Some(f) = line.split('(').nth(1).and_then(|s| s.split(" fps").next()).filter(|_| line.contains(" fps)")) {
            if let Ok(fps) = f.trim().parse::<f32>() {
                if !fmt.is_empty() && size.0 > 0 {
                    modes.push((fmt.clone(), size.0, size.1, fps.round() as u32));
                }
            }
        }
    }
    modes
}

fn usb_id(dev: &str) -> Option<(String, String)> {
    let name = Path::new(dev).file_name()?;
    let mut p = std::fs::canonicalize(Path::new("/sys/class/video4linux").join(name).join("device")).ok()?;
    for _ in 0..4 {
        if let (Ok(v), Ok(i)) = (std::fs::read_to_string(p.join("idVendor")), std::fs::read_to_string(p.join("idProduct"))) {
            return Some((v.trim().to_string(), i.trim().to_string()));
        }
        p = p.parent()?.to_path_buf();
    }
    None
}

/// The mode that gives the most real frames: uncompressed at 60 if the card can, else MJPEG at 60.
fn best_mode(dev: &str) -> Option<(String, u32, u32, u32)> {
    let fake = usb_id(dev).is_some_and(|(v, p)| FAKE_1080P60.contains(&(v.as_str(), p.as_str())));
    v4l2_modes(dev).into_iter().max_by_key(|(fmt, w, h, fps)| {
        let fps = if fake && fmt == "mjpeg" && *h > 720 && *fps > 30 { 30 } else { *fps }; // what it really delivers
        (fps.min(60), (w * h).min(1920 * 1080), fmt != "mjpeg")
    })
}

fn mode_text(m: &(String, u32, u32, u32)) -> String {
    format!("{} {}x{}@{}", m.0, m.1, m.2, m.3)
}

fn parse_mode(s: &str) -> Option<(String, u32, u32, u32)> {
    let (f, rest) = s.split_once(' ')?;
    let (wh, fps) = rest.split_once('@')?;
    let (w, h) = wh.split_once('x')?;
    Some((f.to_string(), w.parse().ok()?, h.parse().ok()?, fps.parse().ok()?))
}

fn ffmpeg_devices(fmt: &str, dummy: &str) -> Vec<String> {
    let (_, err) = run(Command::new(ffmpeg()).args(["-hide_banner", "-f", fmt, "-list_devices", "true", "-i", dummy]));
    if fmt == "avfoundation" {
        let section = err.split("AVFoundation video devices:").nth(1).unwrap_or("").split("AVFoundation audio devices:").next().unwrap_or("");
        section.lines().filter_map(|l| l.rsplit_once("] ").map(|(_, n)| n.trim().to_string())).filter(|n| !n.is_empty()).collect()
    } else {
        err.lines().filter(|l| l.contains("(video)")).filter_map(|l| l.split('"').nth(1).map(str::to_string)).collect()
    }
}

/// Devices that can capture video.
pub fn capture_devices() -> Vec<Entry> {
    if cfg!(target_os = "macos") {
        return ffmpeg_devices("avfoundation", "").into_iter().map(|n| Entry { target: format!("avfoundation:{n}"), label: n, modes: vec![] }).collect();
    }
    if cfg!(windows) {
        return ffmpeg_devices("dshow", "dummy").into_iter().map(|n| Entry { target: format!("dshow:{n}"), label: n, modes: vec![] }).collect();
    }
    let mut devs: Vec<(u32, String)> = std::fs::read_dir("/dev").into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_prefix("video")).and_then(|n| n.parse().ok()).map(|n: u32| (n, format!("/dev/video{n}"))))
        .collect();
    devs.sort();
    let mut out = Vec::new();
    for (n, dev) in devs {
        let (info, _) = run(Command::new("v4l2-ctl").args(["-d", &dev, "--info"]));
        let caps = info.split("Device Caps").nth(1).unwrap_or(if info.is_empty() { "Video Capture" } else { "" });
        if !caps.contains("Video Capture") {
            continue;
        }
        let name = std::fs::read_to_string(format!("/sys/class/video4linux/video{n}/name")).map(|s| s.trim().to_string()).unwrap_or(dev.clone());
        let modes = v4l2_modes(&dev).iter().filter(|m| m.1 >= 1280 || m.3 >= 50).map(mode_text).collect();
        out.push(Entry { label: format!("{name} ({dev})"), target: dev, modes });
    }
    out
}

/// Videos next to the app, in its media folder and the usual video folders.
pub fn media_files() -> Vec<Entry> {
    let home = PathBuf::from(std::env::var_os("HOME").or(std::env::var_os("USERPROFILE")).unwrap_or_default());
    let mut folders = vec![PathBuf::from("media"), PathBuf::from("../media")];
    // macOS asks before an app may read Downloads / Documents / Desktop, so only ~/Movies is scanned there
    if cfg!(target_os = "macos") { folders.push(home.join("Movies")) } else { folders.extend([home.join("Videos"), home.join("Downloads")]) }
    let mut out = Vec::new();
    for folder in folders {
        let mut found: Vec<PathBuf> = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().and_then(|e| e.to_str()).is_some_and(|e| VIDEO_EXT.contains(&e.to_lowercase().as_str()))).collect();
        found.sort();
        for p in found {
            let label = p.file_name().unwrap().to_string_lossy().to_string();
            let target = std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().to_string();
            if !out.iter().any(|e: &Entry| e.target == target) {
                out.push(Entry { label, target, modes: vec![] });
            }
        }
    }
    out
}

#[derive(Default)]
struct Slot {
    frame: Option<Vec<u8>>,
    seq: u64,
    error: String,
}

/// Signalled whenever any source delivers a frame: the renderer paces itself on it.
#[derive(Default)]
pub struct Wake {
    flag: Mutex<bool>,
    cv: Condvar,
}

impl Wake {
    pub fn notify(&self) {
        *self.flag.lock().unwrap() = true;
        self.cv.notify_all();
    }
    /// Wait for a new frame (or the timeout). Returns true if one arrived.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        let g = self.flag.lock().unwrap();
        let (mut g, _) = self.cv.wait_timeout_while(g, timeout, |f| !*f).unwrap();
        std::mem::take(&mut *g)
    }
}

/// Runs ffmpeg in the background and always holds the newest frame.
pub struct Source {
    pub live: bool,
    pub desc: String,
    slot: Arc<Mutex<Slot>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Source {
    pub fn open(target: &str, w: u32, h: u32, yuv: bool, capmode: &str, wake: Option<Arc<Wake>>) -> Self {
        let live = is_live(target);
        let mode = if target.starts_with("/dev/") { parse_mode(capmode).or_else(|| best_mode(target)) } else { None };
        let desc = mode.as_ref().map(mode_text).unwrap_or_else(|| Path::new(target).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        let slot = Arc::new(Mutex::new(Slot::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let cmds = commands(target, w, h, yuv, mode);
        let size = (w * h * if yuv { 2 } else { 4 }) as usize;
        let (s2, st2, c2, t2) = (slot.clone(), stop.clone(), child.clone(), target.to_string());
        std::thread::spawn(move || {
            for args in cmds {
                if st2.load(Ordering::Relaxed) || read(&args, size, &s2, &st2, &c2, wake.as_deref()) {
                    return;
                }
            }
            let mut s = s2.lock().unwrap();
            if s.error.is_empty() {
                s.error = format!("could not open {t2}");
            }
        });
        Source { live, desc, slot, stop, child }
    }

    /// (frame, how many frames arrived since the last call) if there is a new one.
    pub fn latest(&self, seen: &mut u64) -> Option<(Vec<u8>, u64)> {
        let mut s = self.slot.lock().unwrap();
        let f = s.frame.take()?;
        let n = s.seq - *seen;
        *seen = s.seq;
        Some((f, n))
    }
    pub fn error(&self) -> String {
        self.slot.lock().unwrap().error.clone()
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn commands(target: &str, w: u32, h: u32, yuv: bool, mode: Option<(String, u32, u32, u32)>) -> Vec<Vec<String>> {
    let fmt = if yuv { "yuyv422" } else { "rgba" };
    let vf = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,format={fmt}");
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    let tail = s(&["-an", "-sn", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", fmt, "-"]);
    let head = s(&["-hide_banner", "-loglevel", "error", "-nostdin"]);
    let low = s(&["-fflags", "nobuffer", "-flags", "low_delay"]);
    let join = |parts: &[&[String]]| parts.iter().flat_map(|p| p.iter().cloned()).collect::<Vec<String>>();
    let mut out = Vec::new();
    if let Some((kind, name)) = target.split_once(':').filter(|(k, _)| *k == "avfoundation" || *k == "dshow") {
        // ask for 60 fps first; cameras that can't do it are retried at 30, then at their default
        for fps in [Some("60"), Some("30"), None] {
            let rate = fps.map(|f| s(&["-framerate", f])).unwrap_or_default();
            let dev = if kind == "avfoundation" { s(&["-i", &format!("{name}:none")]) } else { s(&["-rtbufsize", "256M", "-i", &format!("video={name}")]) };
            // passthrough: one output frame per captured frame (rawvideo out would otherwise duplicate)
            out.push(join(&[&head, &low, &s(&["-f", kind]), &rate, &dev, &s(&["-fps_mode", "passthrough"]), &tail]));
        }
    } else if target.starts_with("/dev/") {
        let q = s(&["-thread_queue_size", "16"]);
        if let Some((f, mw, mh, fps)) = mode {
            out.push(join(&[&head, &low, &q, &s(&["-f", "v4l2", "-input_format", &f, "-video_size", &format!("{mw}x{mh}"), "-framerate", &fps.to_string(), "-i", target]), &tail]));
        }
        out.push(join(&[&head, &low, &q, &s(&["-f", "v4l2", "-i", target]), &tail]));
    } else {
        let file = s(&["-re", "-stream_loop", "-1", "-i", target]);
        if cfg!(target_os = "linux") {
            out.push(join(&[&head, &s(&["-hwaccel", "vaapi"]), &file, &tail]));
        }
        out.push(join(&[&head, &file, &tail]));
    }
    out
}

/// Read frames until stopped. Returns false if ffmpeg failed before the first frame.
fn read(args: &[String], size: usize, slot: &Mutex<Slot>, stop: &AtomicBool, child: &Mutex<Option<Child>>, wake: Option<&Wake>) -> bool {
    let mut cmd = Command::new(ffmpeg());
    let spawned = quiet(cmd.args(args)).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut proc = match spawned {
        Ok(p) => p,
        Err(e) => {
            slot.lock().unwrap().error = format!("ffmpeg: {e}");
            return false;
        }
    };
    let mut out = proc.stdout.take().unwrap();
    let mut err = proc.stderr.take().unwrap();
    *child.lock().unwrap() = Some(proc);
    let mut got_any = false;
    loop {
        let mut buf = vec![0u8; size];
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        if out.read_exact(&mut buf).is_err() {
            if stop.load(Ordering::Relaxed) {
                return true;
            }
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            let last = text.trim().lines().last().unwrap_or("").to_string();
            if let Some(mut c) = child.lock().unwrap().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let mut s = slot.lock().unwrap();
            s.error = if got_any { format!("source ended: {last}") } else if last.is_empty() { "ffmpeg stopped".into() } else { last };
            return got_any;
        }
        {
            let mut s = slot.lock().unwrap();
            s.frame = Some(buf);
            s.seq += 1;
            s.error.clear();
        }
        if let Some(w) = wake {
            w.notify();
        }
        got_any = true;
    }
}
