"""Effect lab: render effects on real video frames with the GPU engine, as contact sheets.

    python -m bummybend.lab OUTDIR [effect ...] [--combo]

Each sheet: one row per test clip; columns are strength 25% / 50% / 100% at the default
character, then 70% with the character knob low and high.
"""
import subprocess
import sys
from pathlib import Path

import numpy as np

from .ffmpeg import FFMPEG

from .effects import CPU_STAGE, EFFECTS, GPU_ONLY, defaults
from .engine import Engine, request_device

W, H = 960, 540
RUN = 12                     # consecutive frames rendered per cell (so drift/melt/echo settle)
ROOT = Path(__file__).resolve().parent.parent
CLIPS = [
    (ROOT / "media" / "costa-rica-1080p60.mp4", 95.0),
    (Path.home() / "Downloads" / "super-mario-64-completed-in-5-minutes-speed-run-ytmp4.savetube.vip.mp4", 75.0),
    (ROOT / "media" / "costa-rica-1080p60.mp4", 200.0),
]


def grab(path, t, n):
    vf = f"scale={W}:{H}:force_original_aspect_ratio=decrease,pad={W}:{H}:(ow-iw)/2:(oh-ih)/2,format=rgba"
    raw = subprocess.run([FFMPEG, "-v", "error", "-ss", str(t), "-i", str(path), "-frames:v", str(n),
                          "-vf", vf, "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
    return np.frombuffer(raw, np.uint8).reshape(n, H, W, 4)


def save(img, path, scale=0.5):
    h, w = img.shape[:2]
    subprocess.run([FFMPEG, "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", f"{w}x{h}", "-i", "-",
                    "-vf", f"scale=iw*{scale}:ih*{scale}", "-q:v", "3", str(path)],
                   input=np.ascontiguousarray(img).tobytes(), check=True)


class Lab:
    def __init__(self):
        self.engine = Engine(request_device())
        self.engine.configure(W, H)
        self.clips = [grab(p, t, RUN) for p, t in CLIPS if p.exists()]

    def render(self, P, clip, start_frame=1000):
        e = self.engine
        e.melt_ready = e.slip_ready = False
        e.hcount = 0
        t = np.arange(4096) / 48000.0
        e.set_audio((0.6 * np.sin(2 * np.pi * 220 * t) * np.sin(2 * np.pi * 3 * t)).astype(np.float32))
        other = self.clips[(clip + 1) % len(self.clips)]
        for k in range(RUN):
            e.upload2(other[k])
            e.upload(self.clips[clip][k])
            enc = e.device.create_command_encoder()
            bent = e.run(enc, P, start_frame + k)
            e.device.queue.submit([enc.finish()])
        out = e.read_bent() if bent else self.clips[clip][RUN - 1]
        return out

    def sheet(self, cells, path):
        rows = [np.concatenate([self.render(P, c) for P, c in row], axis=1) for row in cells]
        save(np.concatenate(rows, axis=0), path)


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    out = Path(args[0])
    only = set(args[1:])
    out.mkdir(parents=True, exist_ok=True)
    lab = Lab()
    for e in EFFECTS:
        eid = e["id"]
        if eid in GPU_ONLY or eid in CPU_STAGE or (only and eid not in only):
            continue
        cells = []
        for clip in range(len(lab.clips)):
            row = []
            for a, x in [(0.25, e["xdef"]), (0.5, e["xdef"]), (1.0, e["xdef"]), (0.7, 0.1), (0.7, 0.9)]:
                P = defaults()
                P[eid], P[eid + "_x"] = a, x
                row.append((P, clip))
            cells.append(row)
        lab.sheet(cells, out / f"fx-{eid}.jpg")
        print("rendered", eid, flush=True)


if __name__ == "__main__":
    main()
