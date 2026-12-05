"""Video in: a capture card or a looping video file played in real time, via ffmpeg.

Capture devices: V4L2 on Linux (/dev/videoN), AVFoundation on macOS ("avfoundation:NAME"),
DirectShow on Windows ("dshow:NAME").

Frames come out as RGBA (W*H*4 bytes) or, in YUV mode, packed YUYV 4:2:2 (W*H*2 bytes).
"""
import glob
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

import numpy as np

from .ffmpeg import FFMPEG

VIDEO_EXT = {".mp4", ".mkv", ".mov", ".webm", ".avi", ".m4v"}
ROOT = Path(__file__).resolve().parent.parent

# Capture chips whose advertised 1080p60 is really 30 real frames padded with empty ones.
FAKE_1080P60 = {("534d", "2109")}       # MacroSilicon MS2109 (USB 2.0)


def _usb_id(dev):
    """(vendor, product) of a /dev/videoN device, if it is USB."""
    p = (Path("/sys/class/video4linux") / Path(dev).name / "device").resolve()
    for d in [p, *p.parents][:4]:
        v, i = d / "idVendor", d / "idProduct"
        if v.exists() and i.exists():
            return v.read_text().strip(), i.read_text().strip()
    return None


LIVE_PREFIXES = ("/dev/", "avfoundation:", "dshow:")


def is_live(target):
    return target.startswith(LIVE_PREFIXES)


def _ffmpeg_devices(fmt, dummy):
    """Video device names from ffmpeg's own device listing (AVFoundation / DirectShow)."""
    try:
        err = subprocess.run([FFMPEG, "-hide_banner", "-f", fmt, "-list_devices", "true", "-i", dummy],
                             capture_output=True, text=True, timeout=5).stderr
    except (OSError, subprocess.TimeoutExpired):
        return []
    names = []
    if fmt == "avfoundation":
        section = err.split("AVFoundation video devices:", 1)[-1].split("AVFoundation audio devices:", 1)[0]
        names = re.findall(r"\]\s*\[\d+\]\s*(.+)", section)
    else:
        names = [m for m in re.findall(r'"([^"]+)"\s*\(video\)', err)]
    return [n.strip() for n in names]


def capture_devices():
    """[(label, target)] for devices that can capture video."""
    if sys.platform == "darwin":
        return [(n, f"avfoundation:{n}") for n in _ffmpeg_devices("avfoundation", "")]
    if sys.platform == "win32":
        return [(n, f"dshow:{n}") for n in _ffmpeg_devices("dshow", "dummy")]
    out = []
    for dev in sorted(glob.glob("/dev/video*"), key=lambda p: int(p[10:]) if p[10:].isdigit() else 0):
        try:
            info = subprocess.run(["v4l2-ctl", "-d", dev, "--info"], capture_output=True, text=True, timeout=2).stdout
        except (OSError, subprocess.TimeoutExpired):
            info = "Video Capture"
        caps = info.split("Device Caps", 1)[-1]
        if "Video Capture" not in caps:
            continue
        name_file = Path("/sys/class/video4linux") / Path(dev).name / "name"
        name = name_file.read_text().strip() if name_file.exists() else dev
        out.append((f"{name} ({dev})", dev))
    return out


def capture_modes(dev):
    """[(fmt, w, h, fps)] the device offers, e.g. ('mjpeg', 1280, 720, 60). V4L2 only, for now."""
    if not dev.startswith("/dev/"):
        return []
    try:
        txt = subprocess.run(["v4l2-ctl", "-d", dev, "--list-formats-ext"], capture_output=True, text=True,
                             timeout=3).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    modes, fmt, size = [], None, None
    for line in txt.splitlines():
        m = re.search(r"'(\w+)'", line)
        if "[" in line and m:
            fmt = {"MJPG": "mjpeg", "YUYV": "yuyv422", "NV12": "nv12"}.get(m.group(1), m.group(1).lower())
        m = re.search(r"Size: Discrete (\d+)x(\d+)", line)
        if m:
            size = (int(m.group(1)), int(m.group(2)))
        m = re.search(r"\(([\d.]+) fps\)", line)
        if m and fmt and size:
            modes.append((fmt, size[0], size[1], round(float(m.group(1)))))
    return modes


def best_mode(dev):
    """The mode that gives the most real frames: uncompressed at 60 if the card can, else MJPEG at 60."""
    modes = capture_modes(dev)
    fake = _usb_id(dev) in FAKE_1080P60

    def score(m):
        fmt, w, h, fps = m
        if fake and fmt == "mjpeg" and h > 720 and fps > 30:
            fps = 30                       # what it really delivers
        return (min(fps, 60), min(w * h, 1920 * 1080), fmt != "mjpeg")

    return max(modes, key=score) if modes else None


def media_files():
    """[(label, path)] for videos in the project's media folder and the usual video folders.

    macOS asks the user for permission before an app may read Downloads / Documents / Desktop, which
    would block startup on a prompt, so there only ~/Movies is scanned; OPEN VIDEO FILE reaches the rest."""
    out = []
    home = Path.home()
    folders = [ROOT / "media"] + ([home / "Movies"] if sys.platform == "darwin" else
                                  [home / "Videos", home / "Downloads"])
    for folder in folders:
        if folder.is_dir():
            for p in sorted(folder.iterdir()):
                if p.suffix.lower() in VIDEO_EXT and p.is_file():
                    out.append((f"{p.name}", str(p)))
    return out


class Source:
    """Runs ffmpeg in the background and always holds the newest frame."""

    def __init__(self, target, W, H, yuv=False, mode=None):
        self.target, self.W, self.H, self.yuv = target, W, H, yuv
        self.size = W * H * (2 if yuv else 4)
        self.frame = np.zeros(self.size, np.uint8)
        self.seq = 0
        self.fps = 0.0
        self.error = ""
        self.live = is_live(target)
        self.mode = mode or (best_mode(target) if self.live else None)
        self._lock = threading.Lock()
        self.new_frame = threading.Event()     # set whenever a frame arrives: the renderer paces itself on it
        self._stop = False
        self._proc = None
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def describe(self):
        if self.live and self.mode:
            f, w, h, fps = self.mode
            return f"{f} {w}x{h}@{fps}"
        return Path(self.target).name if self.target else "none"

    def _vf(self):
        W, H = self.W, self.H
        fmt = "yuyv422" if self.yuv else "rgba"
        return (f"scale={W}:{H}:force_original_aspect_ratio=decrease:flags=bilinear,"
                f"pad={W}:{H}:(ow-iw)/2:(oh-ih)/2,format={fmt}")

    def _commands(self):
        fmt = "yuyv422" if self.yuv else "rgba"
        tail = ["-an", "-sn", "-vf", self._vf(), "-f", "rawvideo", "-pix_fmt", fmt, "-"]
        head = [FFMPEG, "-hide_banner", "-loglevel", "error", "-nostdin"]
        if self.target.startswith(("avfoundation:", "dshow:")):
            kind, name = self.target.split(":", 1)
            low = ["-fflags", "nobuffer", "-flags", "low_delay"]
            dev = ["-f", "avfoundation", "-i", f"{name}:none"] if kind == "avfoundation" else \
                  ["-f", "dshow", "-rtbufsize", "256M", "-i", f"video={name}"]
            # ask for 60 fps first; cameras that can't do it are retried at 30, then at their default
            for fps in ("60", "30", None):
                rate = ["-framerate", fps] if fps else []
                # passthrough: one output frame per captured frame (rawvideo out would otherwise duplicate)
                yield head + low + dev[:2] + rate + dev[2:] + ["-fps_mode", "passthrough"] + tail
        elif self.live:
            dev = self.target
            low = ["-fflags", "nobuffer", "-flags", "low_delay", "-thread_queue_size", "16"]
            if self.mode:
                f, w, h, fps = self.mode
                yield head + low + ["-f", "v4l2", "-input_format", f, "-video_size", f"{w}x{h}",
                                    "-framerate", str(fps), "-i", dev] + tail
            yield head + low + ["-f", "v4l2", "-i", dev] + tail
        else:
            path = self.target
            yield head + ["-hwaccel", "vaapi", "-re", "-stream_loop", "-1", "-i", path] + tail
            yield head + ["-re", "-stream_loop", "-1", "-i", path] + tail

    def _run(self):
        for cmd in self._commands():
            if self._stop:
                return
            if self._read(cmd):
                return
        if not self.error:
            self.error = "could not open " + self.target

    def _read(self, cmd):
        """Read frames until stopped. Returns False if ffmpeg failed before the first frame."""
        try:
            self._proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)
        except OSError as e:
            self.error = str(e)
            return False
        back = np.empty(self.size, np.uint8)
        view = memoryview(back)
        got_any = False
        count, t0 = 0, time.perf_counter()
        while not self._stop:
            n = 0
            while n < self.size:
                k = self._proc.stdout.readinto(view[n:])
                if not k:
                    break
                n += k
            if n < self.size:
                err = self._proc.stderr.read().decode(errors="replace").strip()
                self._proc.wait()
                if not got_any:
                    self.error = err.splitlines()[-1] if err else "ffmpeg stopped"
                    return False
                self.error = "source ended: " + (err.splitlines()[-1] if err else "")
                return True
            with self._lock:
                self.frame, back = back, self.frame
                view = memoryview(back)
                self.seq += 1
            self.new_frame.set()
            got_any = True
            self.error = ""
            count += 1
            dt = time.perf_counter() - t0
            if dt >= 1.0:
                self.fps, count, t0 = count / dt, 0, time.perf_counter()
        return True

    def latest(self, seen=-1):
        """(seq, frame copy) if there is a frame newer than `seen`, else (seen, None)."""
        with self._lock:
            if self.seq == seen:
                return seen, None
            return self.seq, self.frame.copy()

    def stop(self):
        self._stop = True
        if self._proc and self._proc.poll() is None:
            self._proc.kill()
            try:
                self._proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                pass
