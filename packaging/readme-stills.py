"""Render the README stills: the CC0 sample clip bent by a few patches (real GPU pipeline, no UI).

    .venv/bin/python packaging/readme-stills.py media/okanagan-winter.webm docs/img [--all]

Writes small JPEGs (640x360) so the repo stays light.
"""
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from bummybend import lab  # noqa: E402
from bummybend.effects import defaults  # noqa: E402

# name -> (title, {param: value})
LOOKS = {
    "original": ("Original (CC BY clip, Free Stock Footage)", {}),
    "phaser": ("PHASER", {"phaser": 0.9}),
    "wahwah-flip": ("WAHWAH + FLIP BITS", {"wah": 0.8, "xor": 0.5}),
    "line-length-echo": ("WRONG LINE LENGTH + ECHO", {"skew": 0.35, "echo": 0.7}),
    "palette-diffuse": ("ERROR DIFFUSION + SHOW BYTES AS PALETTE", {"diffuse": 0.8, "palette": 0.7}),
    "composite-hsync": ("COMPOSITE DECODER PHASE ERROR + MISSED HSYNC", {"composite": 0.8, "hsync": 0.5}),
    "sort": ("SORT SAMPLES", {"sort": 0.7}),
    "reverb-crush": ("REVERB + BITCRUSH", {"reverb": 0.8, "crush": 0.6}),
    "wordpad": ("WORDPAD 0A>0D0A", {"wordpad": 0.7}),
    "address-swap": ("ADDRESS BITS SWAPPED", {"addrswap": 0.8}),
    "fft-shift": ("SHIFT FREQUENCIES", {"fshift": 0.8}),
    "rotbits-tape": ("ROTATE BITS + VARISPEED", {"rotbits": 0.6, "tape": 0.8}),
}


def main():
    clip, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    lab.CLIPS = [(clip, float(sys.argv[3]) if len(sys.argv) > 3 and not sys.argv[3].startswith("--") else 12.0)]
    L = lab.Lab()
    for name, (_title, patch) in LOOKS.items():
        P = defaults()
        P.update(patch)
        img = L.render(P, 0) if patch else L.clips[0][lab.RUN - 1]
        lab.save(img, out / f"{name}.jpg", scale=640 / lab.W)
        print("wrote", out / f"{name}.jpg")


if __name__ == "__main__":
    main()
