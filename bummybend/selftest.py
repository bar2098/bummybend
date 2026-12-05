"""bummybend --selftest: run every effect on this machine's GPU without opening a window, then exit.

Used by CI to check each packaged build (AppImage, .app, .exe) actually works. Exit code 0 = pass.
"""
import sys
import time

import numpy as np

from .effects import CPU_STAGE, EFFECTS, defaults
from .engine import Engine, request_device
from .ffmpeg import FFMPEG


def main():
    import subprocess
    import wgpu
    t0 = time.perf_counter()
    dev = request_device()
    info = dev.adapter.info
    print(f"bummybend selftest on {info.get('device', '?')} ({info.get('backend_type', '?')}), "
          f"f16={'shader-f16' in dev.features}")
    e = Engine(dev)
    W, H = 128, 72
    e.configure(W, H)
    rng = np.random.default_rng(1)
    frame = (rng.random((H, W, 4)) * 255).astype(np.uint8)
    e.upload2(frame[::-1].copy())
    e.set_audio(np.sin(np.arange(4096) / 7).astype(np.float32))
    ran = 0
    for fx in EFFECTS:
        if fx["id"] in CPU_STAGE:
            continue
        P = defaults()
        P[fx["id"]] = 1.0
        for k in range(3):
            e.upload(frame)
            enc = dev.create_command_encoder()
            e.run(enc, P, k)
            dev.queue.submit([enc.finish()])
        e.read_bent()
        ran += 1
    ok = subprocess.run([FFMPEG, "-hide_banner", "-version"], capture_output=True).returncode == 0
    print(f"{ran} effects ran in {time.perf_counter() - t0:.1f} s; ffmpeg: {FFMPEG if ok else 'MISSING'}; "
          f"wgpu {wgpu.__version__}")
    return 0 if ok and ran else 1


if __name__ == "__main__":
    sys.exit(main())
