"""Corrupt compressed video for real: frames go into an ffmpeg encoder, the compressed bytes are
damaged on the way out, and a second ffmpeg decodes whatever is left.

JPEG:  bytes inside each JPEG's compressed image data (after the SOS marker) are overwritten.
H.264: keyframes are thrown away and/or motion frames are sent several times (datamosh).
"""
import random
import subprocess
import threading

import numpy as np

from .ffmpeg import FFMPEG


class CodecStage:
    def __init__(self, kind, W, H, pix_fmt, params):
        """kind: 'jpeg' or 'h264'. params(): returns the live dict of knob values."""
        self.kind, self.W, self.H, self.pix_fmt, self.params = kind, W, H, pix_fmt, params
        self.size = W * H * (2 if pix_fmt == "yuyv422" else 4)
        self.frame = None
        self.seq = 0
        self.error = ""
        self._lock = threading.Lock()
        self._in = None
        self._in_ready = threading.Event()
        self._stop = False
        self.rnd = random.Random(7)
        raw = ["-f", "rawvideo", "-pix_fmt", pix_fmt, "-s", f"{W}x{H}", "-r", "60", "-i", "-"]
        head = [FFMPEG, "-hide_banner", "-loglevel", "error", "-nostdin", "-fflags", "nobuffer"]
        if kind == "jpeg":
            q = 2 + round((1 - params().get("jpeg_x", 0.5)) * 29)
            self.quality = q
            enc = head + raw + ["-c:v", "mjpeg", "-q:v", str(q), "-f", "mjpeg", "-"]
            dec = head + ["-err_detect", "ignore_err", "-f", "mjpeg", "-i", "-"]
        else:
            gap = self.gap = 10 + round(params().get("h264drop_x", 0.3) * 290)
            enc = head + raw + ["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-bf", "0",
                                "-g", str(gap), "-x264-params", f"aud=1:scenecut=0:keyint={gap}:min-keyint={gap}",
                                "-f", "h264", "-"]
            dec = head + ["-flags2", "+showall", "-err_detect", "ignore_err", "-f", "h264", "-i", "-"]
        dec += ["-vf", f"scale={W}:{H}", "-f", "rawvideo", "-pix_fmt", pix_fmt, "-"]
        self.enc = subprocess.Popen(enc, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
        self.dec = subprocess.Popen(dec, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0)
        self.first_idr = True
        for fn in (self._feed, self._mangle, self._read):
            threading.Thread(target=fn, daemon=True).start()

    # ---- frames in --------------------------------------------------------------------
    def push(self, frame):
        self._in = frame
        self._in_ready.set()

    def _feed(self):
        while not self._stop:
            if not self._in_ready.wait(0.5):
                continue
            self._in_ready.clear()
            f = self._in
            try:
                self.enc.stdin.write(memoryview(f))
            except (BrokenPipeError, OSError, ValueError):
                self.error = "encoder stopped"
                return

    # ---- compressed bytes: damage them --------------------------------------------------
    def _mangle(self):
        buf = bytearray()
        out = self.enc.stdout
        while not self._stop:
            chunk = out.read1(1 << 16) if hasattr(out, "read1") else out.read(1 << 16)
            if not chunk:
                return
            buf += chunk
            if self.kind == "jpeg":
                buf = self._jpegs(buf)
            else:
                buf = self._h264(buf)

    def _send(self, data):
        try:
            self.dec.stdin.write(data)
        except (BrokenPipeError, OSError, ValueError):
            self.error = "decoder stopped"
            self._stop = True

    def _jpegs(self, buf):
        while True:
            s = buf.find(b"\xff\xd8")
            if s < 0:
                return bytearray()
            e = buf.find(b"\xff\xd9", s + 2)
            if e < 0:
                return buf[s:]
            jpg = bytearray(buf[s:e + 2])
            self._corrupt_jpeg(jpg)
            self._send(bytes(jpg))
            buf = buf[e + 2:]

    def _corrupt_jpeg(self, jpg):
        P = self.params()
        a = P.get("jpeg", 0)
        sos = jpg.find(b"\xff\xda")
        if a <= 0 or sos < 0 or sos + 4 >= len(jpg):
            return
        start = sos + 2 + ((jpg[sos + 2] << 8) | jpg[sos + 3])     # skip the SOS header
        end = len(jpg) - 2
        if end - start < 16:
            return
        for _ in range(1 + round(a * a * 80)):
            k = self.rnd.randrange(start, end)
            if jpg[k - 1] == 0xFF or jpg[k] == 0xFF:              # keep markers and stuffed bytes intact
                continue
            jpg[k] = self.rnd.randrange(0, 255)

    def _h264(self, buf):
        """Split the Annex B stream into access units (each begins with an AUD NAL) and edit them."""
        aud = b"\x00\x00\x00\x01\x09"
        while True:
            s = buf.find(aud)
            if s < 0:
                return buf
            e = buf.find(aud, s + 5)
            if e < 0:
                return buf[s:]
            self._edit_au(bytes(buf[s:e]))
            buf = buf[e:]

    def _edit_au(self, au):
        P = self.params()
        types = set()
        i = 0
        while True:
            i = au.find(b"\x00\x00\x01", i)
            if i < 0 or i + 3 >= len(au):
                break
            types.add(au[i + 3] & 0x1F)
            i += 3
        if 5 in types:                                          # keyframe (IDR)
            if self.first_idr:
                self.first_idr = False
            elif self.rnd.random() < P.get("h264drop", 0):
                return                                          # thrown away
            self._send(au)
            return
        reps = 1
        if 1 in types and self.rnd.random() < P.get("h264rep", 0):
            reps = 2 + round(P.get("h264rep_x", 0.3) * 6)
        for _ in range(reps):
            self._send(au)

    # ---- decoded frames out --------------------------------------------------------------
    def _read(self):
        back = np.empty(self.size, np.uint8)
        view = memoryview(back)
        while not self._stop:
            n = 0
            while n < self.size:
                k = self.dec.stdout.readinto(view[n:])
                if not k:
                    self.error = self.error or "decoder ended"
                    return
                n += k
            with self._lock:
                self.frame, back = back, (self.frame if self.frame is not None else np.empty(self.size, np.uint8))
                view = memoryview(back)
                self.seq += 1

    def latest(self, seen=-1):
        with self._lock:
            if self.frame is None or self.seq == seen:
                return seen, None
            return self.seq, self.frame.copy()

    def stop(self):
        self._stop = True
        self._in_ready.set()
        for p in (self.enc, self.dec):
            try:
                p.kill()
            except OSError:
                pass
