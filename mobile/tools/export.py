"""Export what the phone app shares with the desktop app, so nothing is written twice:

    .venv/bin/python mobile/tools/export.py            # refresh mobile/core/data (commit the result)
    .venv/bin/python mobile/tools/export.py --golden DIR   # also render reference cases with the desktop engine

mobile/core/data gets the WGSL shaders exactly as the desktop engine compiles them, the effect list, and the
codec tables. The golden cases (per-frame GPU parameters and finished frames from the Python engine) are what
`cargo run -p desktop -- --golden DIR` checks the Rust port against.
"""
import json
import sys
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT))
from bummybend import effects as fx, shaders  # noqa: E402
from bummybend.codecs import CODECS, SAMPLE_BYTES, decode_table, encode_table  # noqa: E402
from bummybend.engine import CHUNKED, NBIND, OTHER, POINTWISE, RO  # noqa: E402

DATA = ROOT / "mobile" / "core" / "data"
TAB_LABELS = {"HW": "FAULTS", "DIST": "DISTORT", "MOD": "MODULATE", "FRAME": "FRAMES"}


def export_data():
    DATA.mkdir(parents=True, exist_ok=True)
    (DATA / "compute_f16.wgsl").write_text(shaders.compute_source(True))
    (DATA / "compute_f32.wgsl").write_text(shaders.compute_source(False))
    (DATA / "composite.wgsl").write_text(shaders.COMPOSITE)
    (DATA / "blit.wgsl").write_text(shaders.BLIT)
    meta = {
        "effects": fx.EFFECTS,
        "groups": [{"key": k, "title": t, "where": w, "tab": TAB_LABELS.get(k, k), "color": fx.GROUP_COLORS[k]}
                   for k, t, w in fx.GROUPS],
        "chain": fx.CHAIN,
        "sets": {n: sorted(getattr(fx, n)) for n in ("GPU_ONLY", "CPU_STAGE", "READ_SIDE", "BYTE_SIDE", "EDITS",
                                                    "SHOW_SIDE", "SPECTRAL", "NEEDS_SRC2", "NEEDS_HIST", "NEEDS_AUDIO")},
        "pixfmts": len(fx.PIXFMTS), "palettes": len(fx.PALETTES),
        "codecs": [{"id": k, "name": v, "bytes": SAMPLE_BYTES[k]} for k, v in CODECS.items()],
        "resolutions": fx.RESOLUTIONS,
        "pipelines": {"pointwise": sorted(POINTWISE), "chunked": sorted(CHUNKED), "other": OTHER},
        "read_only_bindings": sorted(RO), "bindings": NBIND,
        "const": {"FX_VEC4": fx.FX_VEC4, "HMAX": fx.HMAX, "TAPS": fx.TAPS, "AUDIO_N": fx.AUDIO_N, "CHUNK": fx.CHUNK,
                  "LUT_ENC": shaders.LUT_ENC, "LUT_TAPS": shaders.LUT_TAPS, "LUT_ROWS": shaders.LUT_ROWS,
                  "LUT_SIZE": shaders.LUT_SIZE, "PARAMS_SIZE": shaders.PARAMS_SIZE,
                  "BITDELAY_D": fx.SLOT["bitdelay_d"]},
    }
    (DATA / "meta.json").write_text(json.dumps(meta, indent=1))
    # 8-bit codec tables: decode = 256 f32, encode = 65536 bytes, for each codec in `codecs` order with 1 byte/sample
    blob = b""
    for k in CODECS:
        if SAMPLE_BYTES[k] == 1:
            blob += decode_table(k).astype("<f4").tobytes() + encode_table(k).astype(np.uint8).tobytes()
    (DATA / "tables.bin").write_bytes(blob)
    print("wrote", DATA)


def test_frames(W, H, n):
    """A deterministic moving test picture (no video file needed on either side)."""
    y, x = np.mgrid[0:H, 0:W]
    out = []
    for k in range(n):
        r = (x * 255 // W + k * 3) % 256
        g = (y * 255 // H) % 256
        b = ((x ^ y) + k * 5) % 256
        blk = (((x // 16) + (y // 16) + k) % 2) * 40
        out.append(np.stack([np.clip(r + blk, 0, 255), g, b, np.full_like(x, 255)], -1).astype(np.uint8))
    return out


def golden(out_dir):
    from bummybend.engine import Engine, request_device
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    W, H, FR = 256, 144, 4
    frames = test_frames(W, H, FR)
    (out / "frames.bin").write_bytes(b"".join(f.tobytes() for f in frames))
    second = frames[-1][::-1].copy()
    (out / "second.bin").write_bytes(second.tobytes())
    audio = (0.6 * np.sin(2 * np.pi * 220 * np.arange(fx.AUDIO_N) / 48000.0)).astype(np.float32)
    (out / "audio.bin").write_bytes(audio.tobytes())

    cases = []
    for e in fx.EFFECTS:
        if e["id"] in fx.CPU_STAGE:
            continue
        cases.append((e["id"], {e["id"]: 1.0}))
        cases.append((e["id"] + "-half", {e["id"]: 0.5, e["id"] + "_x": 0.8}))
    cases += [
        ("clean", {}),
        ("combo", {"phaser": 0.75, "wah": 0.55, "xor": 0.35, "echo": 0.5, "skew": 0.2}),
        ("s16le", {"enc": "s16le", "drive": 0.6, "echo": 0.5}),
        ("s16be-1ch", {"enc": "s16be", "channels": 1, "crush": 0.7}),
        ("alaw-2ch", {"enc": "alaw", "channels": 2, "smear": 0.6, "carry": 0.5}),
        ("pcm-out-ulaw", {"enc": "pcm", "enc_out": "ulaw", "ring": 0.5}),
        ("nodrift", {"drift": False, "tape": 0.7, "stutter": 0.6}),
        ("edits", {"insert": 0.6, "delete": 0.4, "wordpad": 0.5, "dram": 0.5}),
    ]
    index = []
    for name, patch in cases:
        P = fx.defaults()
        P.update(patch)
        eng = Engine(request_device())          # fresh engine: no state carried between cases
        eng.configure(W, H)
        eng.upload2(second)
        eng.set_audio(audio)
        params = []
        bent = False
        for k, f in enumerate(frames):
            eng.upload(f)
            # the numbers the GPU gets for this frame (same call Engine.run makes)
            hc = eng.hcount
            if any(P.get(n, 0) > 0 for n in fx.NEEDS_HIST):
                hc = min(hc + 1, fx.HMAX) if eng.hist is not eng.no_hist else 1
            d = fx.Derived(P, W, H, 500 + k, hc)
            params.append(d.fx.tobytes() + d.decode.astype("<f4").tobytes() + d.taps.astype("<f4").tobytes())
            enc = eng.device.create_command_encoder()
            bent = eng.run(enc, P, 500 + k)
            eng.device.queue.submit([enc.finish()])
        img = eng.read_bent() if bent else frames[-1]
        (out / f"{name}.params").write_bytes(b"".join(params))
        (out / f"{name}.rgba").write_bytes(np.ascontiguousarray(img).tobytes())
        index.append({"name": name, "patch": patch})
    (out / "cases.json").write_text(json.dumps({"w": W, "h": H, "frames": FR, "first_frame": 500, "cases": index}, indent=1))
    print("wrote", len(index), "golden cases to", out)


if __name__ == "__main__":
    export_data()
    if "--golden" in sys.argv:
        golden(sys.argv[sys.argv.index("--golden") + 1])
