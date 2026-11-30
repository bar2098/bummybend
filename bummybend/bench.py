"""Measure what every effect costs on this machine's GPU, and the CPU time spent per frame.

    python -m bummybend.bench [WxH]

GPU ms = wall time per frame with the GPU kept busy (frames submitted back to back, then waited on).
CPU ms = time Python spends preparing and recording one frame (not waiting on the GPU).
"""
import json
import sys
import time
from pathlib import Path

import numpy as np

from .effects import CPU_STAGE, EFFECTS, IDS, NEEDS_AUDIO, defaults
from .engine import Engine, request_device


def main():
    W, H = (int(v) for v in (sys.argv[1] if len(sys.argv) > 1 else "1280x720").split("x"))
    e = Engine(request_device())
    e.configure(W, H)
    frame = (np.random.default_rng(1).random((H, W, 4)) * 255).astype(np.uint8)
    e.upload2(frame)
    e.set_audio(np.zeros(4096, np.float32))

    def run(P, n=40):
        for k in range(5):
            enc = e.device.create_command_encoder(); e.upload(frame); e.run(enc, P, k)
            e.composite(enc, W, H, P); e.device.queue.submit([enc.finish()])
        e.device.queue.read_buffer(e.grab)
        cpu = 0.0
        t0 = time.perf_counter()
        for k in range(n):
            c0 = time.perf_counter()
            enc = e.device.create_command_encoder(); e.upload(frame); e.run(enc, P, 100 + k)
            e.composite(enc, W, H, P); cb = enc.finish()
            cpu += time.perf_counter() - c0
            e.device.queue.submit([cb])
        e.device.queue.read_buffer(e.grab)
        return (time.perf_counter() - t0) / n * 1000, cpu / n * 1000

    # GPUs (the Steam Deck's especially) idle at a low clock and take seconds to ramp up:
    # keep it fully busy for a few seconds first so every number below is at full speed.
    warm = defaults()
    for eid in IDS:
        if eid not in CPU_STAGE and eid not in NEEDS_AUDIO:
            warm[eid] = 1.0
    t_end = time.perf_counter() + 4.0
    while time.perf_counter() < t_end:
        run(warm, 10)
    base, base_cpu = run(defaults())
    print(f"{W}x{H}   baseline (no effects): {base:.2f} ms/frame (cpu {base_cpu:.2f})")
    one = defaults(); one["drive"] = 0.0; one["xor"] = 0.01
    pipe, pipe_cpu = run(one)
    print(f"pipeline on (decode+encode+pack, no effect work): {pipe:.2f} ms (cpu {pipe_cpu:.2f})")
    rows = []
    for fx in EFFECTS:
        eid = fx["id"]
        if eid in CPU_STAGE or eid in NEEDS_AUDIO:
            continue
        P = defaults(); P[eid] = 1.0
        ms, cpu = run(P, 25)
        rows.append((ms - pipe, eid, fx["name"], cpu))
    for extra, eid, name, cpu in sorted(rows, reverse=True):
        print(f"  {name:24s} +{extra:6.2f} ms gpu   cpu {cpu:5.2f} ms")
    # saved for the app's GPU load meter
    path = Path.home() / ".config" / "bummybend" / f"costs-{W}x{H}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps({"base": pipe, "fx": {eid: max(0.0, extra) for extra, eid, _n, _c in rows}}, indent=1))
    print("saved", path)
    P = defaults()
    for eid in IDS:
        if eid not in CPU_STAGE and eid not in NEEDS_AUDIO:
            P[eid] = 1.0
    ms, cpu = run(P, 20)
    print(f"EVERYTHING at 100%: {ms:.2f} ms/frame (cpu {cpu:.2f})   budget at 60 fps: 16.7 ms")


if __name__ == "__main__":
    main()
