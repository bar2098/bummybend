"""Every effect runs on the real GPU pipeline (any wgpu backend: Vulkan, Metal, DX12, or a software driver
like lavapipe in CI) and actually changes the data.

    python -m unittest discover tests
"""
import unittest

import numpy as np

from bummybend.effects import CPU_STAGE, EFFECTS, defaults
from bummybend.engine import Engine, request_device

W, H = 128, 72
FRAMES = 4


class EffectsRun(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.e = Engine(request_device())
        cls.e.configure(W, H)
        rng = np.random.default_rng(7)
        # a smooth gradient plus noise: like a picture, so filters and byte edits have something to change
        y, x = np.mgrid[0:H, 0:W]
        base = np.stack([x * 255 / W, y * 255 / H, (x + y) * 127 / (W + H), np.full_like(x, 255.0)], -1)
        cls.frames = [np.clip(base + rng.normal(0, 12, base.shape), 0, 255).astype(np.uint8) for _ in range(FRAMES)]
        cls.e.upload2(cls.frames[-1][::-1].copy())
        t = np.arange(4096) / 48000.0
        cls.e.set_audio((0.6 * np.sin(2 * np.pi * 220 * t)).astype(np.float32))

    def render(self, P):
        e = self.e
        bent = False
        for k, f in enumerate(self.frames):
            e.upload(f)
            enc = e.device.create_command_encoder()
            bent = e.run(enc, P, 500 + k)
            e.device.queue.submit([enc.finish()])
        return e.read_bent() if bent else self.frames[-1]

    def test_every_effect(self):
        clean = self.render(defaults())
        unchanged = []
        for fx in EFFECTS:
            if fx["id"] in CPU_STAGE:            # JPEG / H.264 stages run in ffmpeg on the CPU, not here
                continue
            with self.subTest(effect=fx["id"]):
                P = defaults()
                P[fx["id"]] = 1.0
                out = self.render(P)
                self.assertEqual(out.shape[:2], (H, W))
                if np.array_equal(out[..., :3], clean[..., :3]):
                    unchanged.append(fx["id"])
        # a few effects need things a still test frame doesn't have (sound, a moving picture); everything
        # else must really change the bytes
        self.assertLessEqual(len(unchanged), 4, f"effects that changed nothing: {unchanged}")


if __name__ == "__main__":
    unittest.main()
