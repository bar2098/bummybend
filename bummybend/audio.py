"""Sound in and out, mono float32 at 48 kHz.

Linux: PipeWire/PulseAudio (parec / pacat), which also offers "what's playing" monitor sources.
macOS / Windows (or Linux without them): sounddevice (PortAudio).
"""
import shutil
import subprocess
import threading
import time

import numpy as np

from .effects import AUDIO_N

RATE = 48000
PULSE = bool(shutil.which("parec") and shutil.which("pacat") and shutil.which("pactl"))
try:
    import sounddevice as sd
except Exception:                         # not installed, or no PortAudio on this system
    sd = None


def audio_sources():
    """[(label, name)] of capture sources (on Linux including sinks' monitors: what's playing)."""
    if not PULSE:
        if not sd:
            return []
        try:
            return [(d["name"][:60], str(i)) for i, d in enumerate(sd.query_devices()) if d["max_input_channels"] > 0]
        except Exception:
            return []
    try:
        out = subprocess.run(["pactl", "list", "short", "sources"], capture_output=True, text=True, timeout=2).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    res = []
    for line in out.splitlines():
        parts = line.split("\t")
        if len(parts) > 1:
            name = parts[1]
            label = name.replace("alsa_input.", "").replace("alsa_output.", "").replace("alsa_loopback_device.", "")
            res.append((label[:60], name))
    return res


class AudioIn:
    """Keeps the last AUDIO_N samples and a smoothed loudness (0..1, auto-gained)."""

    def __init__(self, device=""):
        self.device = device
        self.buf = np.zeros(AUDIO_N, np.float32)
        self.level = 0.0
        self.peak = 0.05
        self.error = ""
        self._lock = threading.Lock()
        self._stop = False
        self._proc = self._stream = None
        if not PULSE:
            if not sd:
                self.error = "no audio input (install sounddevice)"
                return
            try:
                self._stream = sd.InputStream(samplerate=RATE, channels=1, dtype="float32", blocksize=256,
                                              device=int(device) if device.isdigit() else None,
                                              callback=lambda data, *_: self._push(data[:, 0].copy()))
                self._stream.start()
            except Exception as e:
                self.error = f"audio input: {e}"
            return
        cmd = ["parec", "--format=float32le", f"--rate={RATE}", "--channels=1", "--latency-msec=10", "--raw"]
        if device:
            cmd.append(f"--device={device}")
        try:
            self._proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
        except OSError as e:
            self._proc, self.error = None, str(e)
            return
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        chunk = 256
        raw = bytearray(chunk * 4)
        while not self._stop:
            n = self._proc.stdout.readinto(raw)
            if not n:
                self.error = "audio input stopped"
                return
            self._push(np.frombuffer(bytes(raw[:n - n % 4]), np.float32))

    def _push(self, x):
        rms = float(np.sqrt(np.mean(x * x))) if len(x) else 0.0
        with self._lock:
            self.buf = np.roll(self.buf, -len(x))
            self.buf[-len(x):] = x
            self.peak = max(self.peak * 0.9995, rms, 0.01)
            self.raw_level = min(1.0, rms / self.peak)

    def samples(self):
        with self._lock:
            return self.buf.copy()

    def loudness(self, smoothing):
        """Loudness 0..1 with a decay set by smoothing (0 = instant, 1 = slow)."""
        lvl = getattr(self, "raw_level", 0.0)
        k = 0.05 + 0.9 * (1 - smoothing)
        self.level += (lvl - self.level) * k
        return self.level

    def stop(self):
        self._stop = True
        if self._stream:
            self._stream.close()
        if self._proc and self._proc.poll() is None:
            self._proc.kill()


class AudioOut:
    """Plays float32 mono samples on the default output. Never blocks the caller: if the sound
    card falls behind, the oldest queued blocks are dropped."""

    def __init__(self, device=""):
        import queue
        cmd = ["pacat", "--playback", "--format=float32le", f"--rate={RATE}", "--channels=1", "--latency-msec=30", "--raw"]
        if device:
            cmd.append(f"--device={device}")
        self.q = queue.Queue(maxsize=6)
        self._proc = self._stream = None
        if not PULSE:
            if not sd:
                return
            try:
                self._stream = sd.OutputStream(samplerate=RATE, channels=1, dtype="float32", latency="low")
                self._stream.start()
            except Exception:
                self._stream = None
                return
            threading.Thread(target=self._run, daemon=True).start()
            return
        try:
            self._proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
        except OSError:
            self._proc = None
            return
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        while True:
            block = self.q.get()
            if block is None or (self._proc and self._proc.poll() is not None):
                return
            try:
                if self._stream:
                    self._stream.write(np.frombuffer(block, np.float32).reshape(-1, 1))
                else:
                    self._proc.stdin.write(block)
            except Exception:
                return

    def write(self, samples):
        if not (self._proc or self._stream):
            return
        block = np.clip(np.nan_to_num(samples), -1, 1).astype(np.float32).tobytes()
        try:
            self.q.put_nowait(block)
        except Exception:
            try:
                self.q.get_nowait()
                self.q.put_nowait(block)
            except Exception:
                pass

    def stop(self):
        try:
            self.q.put_nowait(None)
        except Exception:
            pass
        if self._stream:
            self._stream.close()
        if self._proc and self._proc.poll() is None:
            self._proc.kill()
