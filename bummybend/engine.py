"""GPU engine: uploads a frame, runs the bend pipeline as compute passes, composites to the screen."""
import math
import struct

import numpy as np
import wgpu

from .codecs import encode_table
from .effects import AUDIO_N, CHUNK, HMAX, NEEDS_HIST, NEEDS_SRC2, SLOT, Derived, out_codec
from .shaders import BLIT, COMPOSITE, LUT_ENC, LUT_ROWS, LUT_SIZE, LUT_TAPS, PARAMS_SIZE, compute_source

BU = wgpu.BufferUsage
TU = wgpu.TextureUsage
SS = wgpu.ShaderStage

POINTWISE = {"skew", "slip", "jitter", "mul2", "add2", "audmix", "soundloop", "crush", "ring", "wobble", "tape",
             "echo", "reverb", "stutter", "scatter", "reverse", "chdelay", "chswap", "melt"}
CHUNKED = {"smear", "edge", "phaser", "wah", "diffuse"}      # one thread per CHUNK samples, 64 per workgroup
OTHER = ["decode", "decode2", "encode", "carry", "edit_scan1", "edit_scan2", "edit_scatter", "pack",
         "pack_clean", "loopgrab", "spec_block", "spec_combine", "sort", "dram"]
RO = {1, 3, 5, 6, 7, 8, 12, 13, 14, 15, 17}       # read-only storage bindings
RW = {2, 4, 9, 10, 11, 16, 18, 19}
NBIND = 20


def request_device():
    adapter = wgpu.gpu.request_adapter_sync(power_preference="high-performance")
    L = adapter.limits
    want = {
        "max-storage-buffers-per-shader-stage": 20,
        "max-storage-buffer-binding-size": min(L["max-storage-buffer-binding-size"], 1 << 30),
        "max-buffer-size": min(L["max-buffer-size"], 1 << 30),
        "max-compute-workgroup-storage-size": min(L["max-compute-workgroup-storage-size"], 32768),
    }
    # f16 sample storage halves the memory traffic of every pass, where the GPU supports it
    feats = ["shader-f16"] if "shader-f16" in adapter.features else []
    return adapter.request_device_sync(required_features=feats, required_limits=want)


class Engine:
    def __init__(self, device):
        self.device = device
        d = device
        entries = [{"binding": 0, "visibility": SS.COMPUTE, "buffer": {"type": wgpu.BufferBindingType.uniform}}]
        for b in range(1, NBIND):
            t = wgpu.BufferBindingType.read_only_storage if b in RO else wgpu.BufferBindingType.storage
            entries.append({"binding": b, "visibility": SS.COMPUTE, "buffer": {"type": t}})
        self.layout = d.create_bind_group_layout(entries=entries)
        self.half = "shader-f16" in d.features
        self.es = 2 if self.half else 4                   # bytes per stored sample
        module = d.create_shader_module(code=compute_source(self.half))
        pl = d.create_pipeline_layout(bind_group_layouts=[self.layout])
        self.pipes = {n: d.create_compute_pipeline(layout=pl, compute={"module": module, "entry_point": n})
                      for n in sorted(POINTWISE | CHUNKED) + OTHER}
        self.params = d.create_buffer(size=PARAMS_SIZE, usage=BU.UNIFORM | BU.COPY_DST)
        self.lut = d.create_buffer(size=LUT_SIZE * 4, usage=BU.STORAGE | BU.COPY_DST)
        self.audio = d.create_buffer(size=AUDIO_N * 4, usage=BU.STORAGE | BU.COPY_DST)
        self.grab = d.create_buffer(size=800 * 4, usage=BU.COPY_DST | BU.COPY_SRC)
        # small placeholders until the big buffers are needed (one each: a buffer can't be bound read-only and writable at once)
        self.dummy = d.create_buffer(size=1024, usage=BU.STORAGE | BU.COPY_DST)
        self.no_hist = d.create_buffer(size=1024, usage=BU.STORAGE | BU.COPY_DST)
        self.no_spec = d.create_buffer(size=1024, usage=BU.STORAGE | BU.COPY_DST)
        self.no_fft = d.create_buffer(size=1024, usage=BU.STORAGE | BU.COPY_DST)
        self.no_dram = d.create_buffer(size=1024, usage=BU.STORAGE | BU.COPY_DST)
        self.enc_name = None
        self.taps_key = None

        # composite + blit
        self.lin = d.create_sampler(mag_filter="linear", min_filter="linear")
        self.near = d.create_sampler(mag_filter="nearest", min_filter="nearest")
        self.cuni = d.create_buffer(size=32, usage=BU.UNIFORM | BU.COPY_DST)
        tex = {"sample_type": wgpu.TextureSampleType.float}
        self.clayout = d.create_bind_group_layout(entries=[
            {"binding": 0, "visibility": SS.FRAGMENT, "buffer": {"type": wgpu.BufferBindingType.uniform}},
            {"binding": 1, "visibility": SS.FRAGMENT, "texture": tex},
            {"binding": 2, "visibility": SS.FRAGMENT, "texture": tex},
            {"binding": 3, "visibility": SS.FRAGMENT, "texture": tex},
            {"binding": 4, "visibility": SS.FRAGMENT, "sampler": {"type": wgpu.SamplerBindingType.filtering}},
            {"binding": 5, "visibility": SS.FRAGMENT, "sampler": {"type": wgpu.SamplerBindingType.filtering}},
        ])
        cm = d.create_shader_module(code=COMPOSITE)
        self.cpipe = d.create_render_pipeline(
            layout=d.create_pipeline_layout(bind_group_layouts=[self.clayout]),
            vertex={"module": cm, "entry_point": "vs"},
            fragment={"module": cm, "entry_point": "fs", "targets": [{"format": "rgba8unorm"}]},
            primitive={"topology": "triangle-list"})
        self.blayout = d.create_bind_group_layout(entries=[
            {"binding": 0, "visibility": SS.FRAGMENT, "texture": tex},
            {"binding": 1, "visibility": SS.FRAGMENT, "sampler": {"type": wgpu.SamplerBindingType.filtering}},
        ])
        self.bmodule = d.create_shader_module(code=BLIT)
        self.bpipes = {}
        self.W = self.H = 0
        self.out_size = (0, 0)
        self.cur = None
        self.cur_version = 0
        self.melt_ready = False
        self.slip_ready = False
        self.new_input = False
        self.has_src2 = False
        self.hhead, self.hcount = 0, 0
        self.loop_active = False

    # ---- sizing -------------------------------------------------------------

    def configure(self, W, H):
        if (W, H) == (self.W, self.H):
            return
        assert (W * 4) % 256 == 0, "width must be a multiple of 64"
        d = self.device
        self.W, self.H = W, H
        nb = W * H * 3                                      # largest byte stream (RGB)
        stor = BU.STORAGE | BU.COPY_SRC | BU.COPY_DST
        self.A = d.create_buffer(size=nb * 4, usage=stor)
        self.B = d.create_buffer(size=nb * 4, usage=stor)
        self.S2 = d.create_buffer(size=nb * 4, usage=stor)
        self.echo_prev = d.create_buffer(size=nb * 4, usage=stor)
        self.melt_mem = d.create_buffer(size=nb * 4, usage=stor)
        self.slip_prev = d.create_buffer(size=nb * 4, usage=stor)
        self.byteA = d.create_buffer(size=nb * 4, usage=stor)
        self.byteB = d.create_buffer(size=nb * 4, usage=stor)
        self.scanW = d.create_buffer(size=nb * 4, usage=stor)
        self.scanB = d.create_buffer(size=(nb // 1024 + 1024) * 4, usage=stor)
        self.inpix = d.create_buffer(size=W * H * 4, usage=stor)
        self.inpix2 = d.create_buffer(size=W * H * 4, usage=stor)
        self.outpix = d.create_buffer(size=W * H * 4, usage=stor)
        self.hist = self.no_hist                            # allocated when first needed
        self.spec_mem = self.no_spec
        self.fftT = self.no_fft
        self.dram_mem = self.no_dram
        self.dram_ready = False
        texu = TU.TEXTURE_BINDING | TU.COPY_DST | TU.COPY_SRC
        self.bent = d.create_texture(size=(W, H, 1), format="rgba8unorm", usage=texu)
        self.clean = d.create_texture(size=(W, H, 1), format="rgba8unorm", usage=texu)
        self.groups = {}
        self.melt_ready = self.slip_ready = False
        self.hhead, self.hcount = 0, 0
        self.out_size = (0, 0)                              # rebuild composite bindings

    def ensure_hist(self):
        if self.hist is self.no_hist:
            self.hist = self.device.create_buffer(size=HMAX * self.W * self.H * 4, usage=BU.STORAGE | BU.COPY_DST)
            self.groups = {}
            self.hcount = 0

    def ensure_spec(self, N):
        nspec = math.ceil(N / 256)
        if self.fftT is self.no_fft or self.fftT.size < nspec * 512 * 4:
            self.fftT = self.device.create_buffer(size=nspec * 512 * 4, usage=BU.STORAGE)
            self.spec_mem = self.device.create_buffer(size=nspec * 1024 * 4, usage=BU.STORAGE)
            self.groups = {}

    def upload(self, frame):
        """frame: the input frame's bytes (RGBA pixels, or packed YUYV)."""
        self.device.queue.write_buffer(self.inpix, 0, frame)
        self.new_input = True

    def upload2(self, frame):
        self.device.queue.write_buffer(self.inpix2, 0, frame)
        self.has_src2 = True

    def set_audio(self, samples):
        self.device.queue.write_buffer(self.audio, 0, np.ascontiguousarray(samples, np.float32))

    def read_grab(self):
        return np.frombuffer(self.device.queue.read_buffer(self.grab), np.float32).copy()

    # ---- bend ---------------------------------------------------------------

    def group(self, src, dst, bsrc, bdst, s2=None):
        s2 = s2 if s2 is not None else self.S2
        key = (id(src), id(dst), id(bsrc), id(bdst), id(s2))
        g = self.groups.get(key)
        if g is None:
            res = {0: self.params, 1: src, 2: dst, 3: self.inpix, 4: self.outpix, 5: self.lut, 6: self.echo_prev,
                   7: self.melt_mem, 8: bsrc, 9: bdst, 10: self.scanW, 11: self.scanB, 12: self.hist,
                   13: self.inpix2, 14: s2, 15: self.slip_prev, 16: self.spec_mem, 17: self.audio, 18: self.fftT,
                   19: self.dram_mem}
            g = self.device.create_bind_group(layout=self.layout, entries=[
                {"binding": b, "resource": {"buffer": buf}} for b, buf in res.items()])
            self.groups[key] = g
        return g

    def run(self, enc, P, frame):
        q = self.device.queue
        W, H = self.W, self.H
        if any(P.get(n, 0) > 0 for n in NEEDS_HIST):
            self.ensure_hist()
            if self.new_input:
                self.hhead = (self.hhead + 1) % HMAX
                enc.copy_buffer_to_buffer(self.inpix, 0, self.hist, self.hhead * W * H * 4, W * H * 4)
                self.hcount = min(self.hcount + 1, HMAX)
        self.new_input = False
        d = Derived(P, W, H, frame, self.hcount)
        lay = d.lay

        # All dispatches go into one compute pass (much less Python/driver overhead than one pass
        # each); the pass is closed only when a buffer copy has to happen in between.
        cpass = [None]

        def dispatch(name, group, n):
            if cpass[0] is None:
                cpass[0] = enc.begin_compute_pass()
            cp = cpass[0]
            cp.set_pipeline(self.pipes[name])
            cp.set_bind_group(0, group)
            cp.dispatch_workgroups(max(1, n))

        def close():
            if cpass[0] is not None:
                cpass[0].end()
                cpass[0] = None

        texcopy = {"bytes_per_row": W * 4, "rows_per_image": H}
        size = (W, H, 1)
        need_src2 = self.has_src2 and any(P.get(n, 0) > 0 for n in NEEDS_SRC2)
        if need_src2 and P.get("xor2", 0) > 0 and not any(P.get(n, 0) > 0 for n in NEEDS_SRC2 - {"xor2"}):
            need_src2 = False                               # XOR reads the bytes directly; no decode needed
        d.active = [n for n in d.active if n not in ("mul2", "add2") or self.has_src2]
        bend = bool(d.active) or d.read_side or d.byte_side or d.edits or d.show_side or d.dram
        loop_on = "soundloop" in d.active

        span = d.loop_span
        loop_start = max(0, (lay.PL - span) // 2)
        nspec = math.ceil(lay.NS / 256)
        nblk = math.ceil(lay.NB / 1024)
        melt_on = "melt" in d.active
        slip_on = "slip" in d.active
        if d.dram:                                          # RAM NOT REFRESHED keeps its own frame store
            if self.dram_mem is self.no_dram:
                self.dram_mem = self.device.create_buffer(size=self.W * self.H * 3 * 4, usage=BU.STORAGE)
                self.groups = {}
            d.fx[2 * SLOT["dram"]][2] = 0.0 if self.dram_ready else 1.0
        if d.hsync_rows is not None:
            q.write_buffer(self.lut, LUT_ROWS * 4, d.hsync_rows.astype(np.uint32))
        head = struct.pack("24I", W, H, lay.NS, lay.L, lay.rows, lay.unit, lay.C, frame & 0xFFFFFFFF,
                           lay.PL, int(bool(P["drift"])), int(melt_on and self.melt_ready), CHUNK,
                           lay.NB, lay.SB, int(lay.yuv), int(P["enc"].endswith("be")),
                           self.hhead, self.hcount, lay.words, nblk, nspec, loop_start, 0, 0)
        q.write_buffer(self.params, 0, head + d.fx.tobytes())

        # clean picture
        if lay.yuv:
            dispatch("pack_clean", self.group(self.A, self.B, self.byteB, self.byteA), math.ceil(W * H / 256))
            close()
            enc.copy_buffer_to_texture({"buffer": self.byteA, **texcopy}, {"texture": self.clean}, size)
        else:
            enc.copy_buffer_to_texture({"buffer": self.inpix, **texcopy}, {"texture": self.clean}, size)
        if not bend:
            enc.copy_texture_to_texture({"texture": self.clean}, {"texture": self.bent}, size)
            self.melt_ready = self.slip_ready = False
            self.loop_active = False
            return False

        # tables
        if lay.SB == 1:
            oc = out_codec(P)
            if oc != self.enc_name:
                q.write_buffer(self.lut, LUT_ENC * 4, encode_table(oc))
                self.enc_name = oc
        q.write_buffer(self.lut, 0, d.decode.view(np.uint32))
        tk = (P["reverb_x"], d.L)
        if P["reverb"] > 0 and tk != self.taps_key:
            q.write_buffer(self.lut, LUT_TAPS * 4, d.taps.reshape(-1).view(np.uint32))
            self.taps_key = tk
        if "spectral" in d.active:
            self.ensure_spec(lay.NS)

        pts = math.ceil(lay.NS / 256)
        bpts = math.ceil(lay.NB / 256)
        if need_src2:
            dispatch("decode2", self.group(self.A, self.S2, self.byteB, self.byteA, s2=self.dummy), pts)
        dispatch("decode", self.group(self.B, self.A, self.byteB, self.byteA), pts)
        cur, other = self.A, self.B
        for name in d.active:
            g = self.group(cur, other, self.byteB, self.byteA)
            if name == "spectral":
                dispatch("spec_block", g, nspec)
                dispatch("spec_combine", g, pts)
            elif name in CHUNKED:
                dispatch(name, g, math.ceil(math.ceil(lay.NS / CHUNK) / 64))
            else:
                if name == "soundloop":
                    dispatch("loopgrab", g, 4)
                    close()
                    enc.copy_buffer_to_buffer(self.scanB, 0, self.grab, 0, 800 * 4)
                dispatch(name, g, pts)
            if name in ("slip", "melt") or (name == "echo" and P["drift"]):
                close()
            if name == "slip":
                enc.copy_buffer_to_buffer(cur, 0, self.slip_prev, 0, lay.NS * self.es)
            if name == "echo" and P["drift"]:
                enc.copy_buffer_to_buffer(cur, 0, self.echo_prev, 0, lay.NS * self.es)
            if name == "melt":
                enc.copy_buffer_to_buffer(other, 0, self.melt_mem, 0, lay.NS * self.es)
            cur, other = other, cur
        self.melt_ready = melt_on
        self.slip_ready = slip_on
        self.loop_active = loop_on

        # samples -> bytes, then the byte stage
        dispatch("encode", self.group(cur, other, self.byteB, self.byteA), bpts)
        bcur, bother = self.byteA, self.byteB
        if P.get("carry", 0) > 0:
            dispatch("carry", self.group(cur, other, bcur, bother), bpts)
            bcur, bother = bother, bcur
        if d.edits:
            close()
            enc.clear_buffer(bother, 0, lay.NB * 4)
            g = self.group(cur, other, bcur, bother)
            dispatch("edit_scan1", g, nblk)
            dispatch("edit_scan2", g, 1)
            dispatch("edit_scatter", g, bpts)
            bcur, bother = bother, bcur
        if d.dram:
            dispatch("dram", self.group(cur, other, bcur, bother), bpts)
            bcur, bother = bother, bcur
        self.dram_ready = d.dram
        dispatch("pack", self.group(cur, other, bcur, bother), math.ceil(W * H / 256))
        close()
        enc.copy_buffer_to_texture({"buffer": self.outpix, **texcopy}, {"texture": self.bent}, size)
        return True

    # ---- composite ----------------------------------------------------------

    def composite(self, enc, out_w, out_h, P):
        d = self.device
        out_w, out_h = max(1, int(out_w)), max(1, int(out_h))
        if (out_w, out_h) != self.out_size:
            u = TU.RENDER_ATTACHMENT | TU.TEXTURE_BINDING | TU.COPY_SRC | TU.COPY_DST
            self.cur = d.create_texture(size=(out_w, out_h, 1), format="rgba8unorm", usage=u)
            self.prev = d.create_texture(size=(out_w, out_h, 1), format="rgba8unorm", usage=u)
            self.cur_view = self.cur.create_view()
            self.cgroup = d.create_bind_group(layout=self.clayout, entries=[
                {"binding": 0, "resource": {"buffer": self.cuni}},
                {"binding": 1, "resource": self.bent.create_view()},
                {"binding": 2, "resource": self.clean.create_view()},
                {"binding": 3, "resource": self.prev.create_view()},
                {"binding": 4, "resource": self.lin},
                {"binding": 5, "resource": self.near},
            ])
            self.bgroups = {}
            self.out_size = (out_w, out_h)
            self.cur_version += 1
        img_ar, out_ar = self.W / self.H, out_w / out_h
        fit = (img_ar / out_ar, 1.0) if img_ar < out_ar else (1.0, out_ar / img_ar)
        ta, tx = P["trails"], P["trails_x"]
        self.device.queue.write_buffer(self.cuni, 0, struct.pack(
            "8f", fit[0], fit[1], P["mix"], 0.55 + 0.44 * ta, (tx - 0.5) * 0.08,
            1.0 if P["pixel"] else 0.0, 1.0 if ta > 0 else 0.0, 0.0))
        rp = enc.begin_render_pass(color_attachments=[{
            "view": self.cur_view, "load_op": "clear", "store_op": "store", "clear_value": (0, 0, 0, 1)}])
        rp.set_pipeline(self.cpipe)
        rp.set_bind_group(0, self.cgroup)
        rp.draw(3)
        rp.end()
        enc.copy_texture_to_texture({"texture": self.cur}, {"texture": self.prev}, (out_w, out_h, 1))

    def blit(self, enc, view, fmt):
        if fmt not in self.bpipes:
            d = self.device
            self.bpipes[fmt] = d.create_render_pipeline(
                layout=d.create_pipeline_layout(bind_group_layouts=[self.blayout]),
                vertex={"module": self.bmodule, "entry_point": "vs"},
                fragment={"module": self.bmodule, "entry_point": "fs", "targets": [{"format": fmt}]},
                primitive={"topology": "triangle-list"})
        if fmt not in self.bgroups:
            self.bgroups[fmt] = self.device.create_bind_group(layout=self.blayout, entries=[
                {"binding": 0, "resource": self.cur_view}, {"binding": 1, "resource": self.lin}])
        rp = enc.begin_render_pass(color_attachments=[{
            "view": view, "load_op": "clear", "store_op": "store", "clear_value": (0, 0, 0, 1)}])
        rp.set_pipeline(self.bpipes[fmt])
        rp.set_bind_group(0, self.bgroups[fmt])
        rp.draw(3)
        rp.end()

    # ---- readback -----------------------------------------------------------

    def read_bent(self):
        """The bent frame at bend resolution, as an (H, W, 4) uint8 array."""
        bpr = self.W * 4
        data = self.device.queue.read_texture({"texture": self.bent}, {"bytes_per_row": bpr, "rows_per_image": self.H},
                                              (self.W, self.H, 1))
        return np.frombuffer(data, np.uint8).reshape(self.H, self.W, 4)

    def read_screen(self):
        """What the output window shows, as an (h, w, 4) uint8 array."""
        w, h = self.out_size
        bpr = (w * 4 + 255) // 256 * 256
        data = self.device.queue.read_texture({"texture": self.cur}, {"bytes_per_row": bpr, "rows_per_image": h}, (w, h, 1))
        return np.frombuffer(data, np.uint8).reshape(h, bpr // 4, 4)[:, :w]
