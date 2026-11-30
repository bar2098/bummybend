"""The effect list, the default state, and the per-frame numbers the shaders need.

Every effect has a main knob `<id>` (0 = off, 1 = max) and one or two more knobs `<id>_x`, `<id>_y` (0..1).
Names say literally what is done to the data.
"""
import math
import random

import numpy as np

from .codecs import SAMPLE_BYTES, decode_table

TAU = math.tau


def fx(eid, group, name, x, xdef, hint, y=None, ydef=0.0, main="AMOUNT"):
    return {"id": eid, "group": group, "name": name, "x": x, "xdef": xdef, "y": y, "ydef": ydef,
            "main": main, "hint": hint}


# Groups, in UI order: (key, title, what stage of the pipeline they act at)
GROUPS = [
    ("READ", "READ THE BYTES WRONG", "Applied while the frame's bytes are read in, before they become samples."),
    ("BYTES", "EDIT THE WRITTEN BYTES", "Applied to the bytes after the samples are written back, like a hex editor."),
    ("DITHER", "DITHER", "Values cut down to fewer levels, with the rounding spread out as patterns or noise."),
    ("SHOW", "SHOW THE BYTES WRONG", "Applied when the finished bytes are turned back into pixels."),
    ("HW", "HARDWARE FAULTS", "The ways real video hardware breaks: frame-store address and data lines, RAM that isn't "
     "refreshed, HDMI link bit errors, lost sync, scaler buffers, interlacing, composite colour decoding."),
    ("DIST", "AUDIO: DISTORT + FILTER", "Audio effects on the samples."),
    ("MOD", "AUDIO: MODULATE", "Audio effects on the samples, swept by an oscillator."),
    ("TIME", "AUDIO: TIME + BUFFER", "Audio effects that move samples around in time."),
    ("FFT", "FFT: EDIT THE SPECTRUM", "The samples go through a 512-point FFT, get edited, and come back."),
    ("MIX", "OTHER STREAMS", "Another video, an older frame, or sound mixed into the data."),
    ("CODEC", "CORRUPT COMPRESSED VIDEO", "The frame is compressed, the compressed bytes are damaged, then decoded."),
    ("FRAME", "BETWEEN FRAMES", "Uses the previous output frame."),
]
GROUP_COLORS = {
    "READ": (1.0, 0.24, 0.5), "BYTES": (1.0, 0.85, 0.2), "DITHER": (0.82, 0.82, 0.86), "SHOW": (0.95, 0.42, 0.95),
    "HW": (0.35, 1.0, 0.75), "DIST": (1.0, 0.55, 0.1), "MOD": (0.2, 0.85, 1.0),
    "TIME": (0.55, 1.0, 0.3), "FFT": (0.4, 0.55, 1.0), "MIX": (1.0, 0.5, 0.85), "CODEC": (1.0, 0.3, 0.25),
    "FRAME": (0.75, 0.45, 1.0),
}

EFFECTS = [
    # READ THE BYTES WRONG
    fx("skew", "READ", "WRONG LINE LENGTH", "BYTES/LINE", 0.5, "Each line is read with extra bytes, so rows lean and wrap."),
    fx("slip", "READ", "WRONG FRAME LENGTH", "LINE FRACTION", 0.3,
       "Frames are cut from the stream at the wrong length, so the frame edge crawls through the picture."),
    fx("skip", "READ", "SKIP BYTES", "EXTRA BYTES", 0.0,
       "The first N bytes are skipped (like a wrong header size). 1 or 2 extra bytes rotate the colours."),
    fx("jitter", "READ", "RANDOM LINE SHIFT", "LINES HIT", 0.5, "Random lines are read from a shifted position."),
    fx("split", "READ", "OFFSET R G B", "ANGLE", 0.1, "Red, green and blue are read from different positions (RGB only)."),
    fx("bitdelay", "READ", "BIT PLANE DELAY", "WHICH BITS", 0.8,
       "Each bit of every byte comes from a different past frame. WHICH BITS: low = low bits late, high = high bits late."),
    fx("xorold", "READ", "XOR WITH OLD FRAME", "FRAMES BACK", 0.2, "The bytes are XORed with the bytes of a frame from the past."),
    # EDIT THE WRITTEN BYTES
    fx("xor", "BYTES", "FLIP BITS", "BAND SIZE", 0.4, "Bits are flipped (XOR) in bands of the stream. More = more bits, up to the top bit."),
    fx("rotbits", "BYTES", "ROTATE BITS", "BAND SIZE", 0.5, "The bits inside each byte are rotated left, in bands of the stream."),
    fx("carry", "BYTES", "ADD WITH CARRY", "BAND SIZE", 0.5,
       "A number is added to every byte and the overflow carries into the next byte, like one giant integer."),
    fx("replace", "BYTES", "REPLACE BYTE VALUE", "FIND", 0.5,
       "Bytes near the FIND value are replaced with the REPLACE value. More = a wider range of values matched.",
       y="REPLACE WITH", ydef=0.0),
    fx("insert", "BYTES", "INSERT BYTES", "BYTES EACH", 0.1,
       "Random bytes are inserted; everything after each insert shifts along, so the picture shears below it."),
    fx("delete", "BYTES", "DELETE BYTES", "BYTES EACH", 0.1,
       "Bytes are deleted; everything after pulls back. The end of the frame runs out and goes black."),
    fx("wordpad", "BYTES", "WORDPAD 0A>0D0A", "MATCH BYTE", 10 / 255,
       "Like saving an image in WordPad: a 0D byte is inserted before every 0A byte. More = more of the matches."),
    fx("swapnib", "BYTES", "SWAP NIBBLES", "BAND SIZE", 0.5,
       "The two 4-bit halves of every byte swap places, in bands of the stream."),
    fx("graycode", "BYTES", "GRAY CODE", "BAND SIZE", 0.5,
       "Every byte is replaced by its Gray code (byte XOR byte>>1), so neighbouring values scatter."),
    fx("shiftbits", "BYTES", "SHIFT BITS", "LEFT / RIGHT", 0.3,
       "Every byte's bits are shifted out and the gap fills with zeros. More = more bits lost."),
    fx("xorcount", "BYTES", "XOR WITH BYTE COUNTER", "COUNT SPEED", 0.5,
       "Every byte is XORed with its own position in the stream (a counter): moire stripes."),
    fx("dropnth", "BYTES", "DROP EVERY NTH BYTE", "N", 0.3,
       "Every Nth byte is deleted, so everything after it slides one more byte each time."),
    fx("dupnth", "BYTES", "DOUBLE EVERY NTH BYTE", "N", 0.3,
       "Every Nth byte is written twice, so everything after it slides the other way."),
    # DITHER
    fx("bayer", "DITHER", "BAYER DITHER", "MATRIX SIZE", 0.5,
       "Written bytes cut to fewer levels using an ordered (Bayer) threshold pattern. More = fewer levels, down to 1 bit."),
    fx("randdither", "DITHER", "RANDOM DITHER", "NOISE", 0.5,
       "Written bytes cut to fewer levels using random thresholds that change every frame."),
    fx("diffuse", "DITHER", "ERROR DIFFUSION", "ERROR CARRIED", 0.8,
       "Samples cut to a few levels, each sample's rounding error pushed onto the next one "
       "(1D Floyd-Steinberg, the same thing as audio noise shaping)."),
    # SHOW THE BYTES WRONG
    fx("pixfmt", "SHOW", "WRONG PIXEL FORMAT", "FORMAT", 0.4,
       "The bytes are turned into pixels as if they were another format. FORMAT: RGBA, BGR, RGB565, GRAY8, "
       "RGB332, YUV. Applied in bands; more = more of the picture."),
    fx("palette", "SHOW", "SHOW BYTES AS PALETTE", "PALETTE", 0.2,
       "Each pixel's first byte is used as an index into a colour palette. PALETTE: rainbow, VGA, thermal, cycling."),
    # HARDWARE FAULTS
    fx("addrstuck", "HW", "ADDRESS BIT STUCK", "ADDRESS BIT", 0.4,
       "One bit of every frame-store read address is stuck at 0 or 1, like a RAM address pin grounded or tied "
       "high. Low bits repeat runs of bytes; high bits repeat bands of lines. AMOUNT = how much of the frame the "
       "flaky contact touches.", y="LOW / HIGH", ydef=0.0),
    fx("addrswap", "HW", "ADDRESS BITS SWAPPED", "BIT A", 0.3,
       "Two frame-store address lines are swapped, as if two RAM address pins were miswired.", y="BIT B", ydef=0.7),
    fx("addrbridge", "HW", "ADDRESS BITS SHORTED", "BIT A", 0.3,
       "Two address lines are wired together, so both read as A AND B.", y="BIT B", ydef=0.7),
    fx("addraudio", "HW", "AUDIO ON ADDRESS LINE", "ADDRESS BIT", 0.4,
       "The audio input drives one frame-store address bit (the AVE5 bend: audio into a RAM pin through a pot). "
       "AMOUNT sets the threshold."),
    fx("datalow", "HW", "DATA BIT STUCK LOW", "DATA BIT", 0.9,
       "One data-bus bit reads 0 on one channel (or all). CHANNEL: R/Y, G/U, B/V, all.", y="CHANNEL", ydef=1.0),
    fx("datahigh", "HW", "DATA BIT STUCK HIGH", "DATA BIT", 0.9,
       "One data-bus bit reads 1 on one channel (or all). CHANNEL: R/Y, G/U, B/V, all.", y="CHANNEL", ydef=1.0),
    fx("dram", "HW", "RAM NOT REFRESHED", "RETENTION", 0.5,
       "A frame store whose writes fail on some rows (AMOUNT) and which isn't refreshed: every bit decays to "
       "its ground state after its own random retention time, in alternating 64-row blocks."),
    fx("tmdserr", "HW", "HDMI BIT ERRORS", "BURST LENGTH", 0.3,
       "Each byte is encoded to its 10-bit HDMI (TMDS) symbol, bits of the symbol are flipped in bursts, and "
       "it's decoded again. CHANNEL: blue, green, red, all. (Running disparity approximated per byte.)",
       y="CHANNEL", ydef=1.0),
    fx("tmdsdrop", "HW", "HDMI CHANNEL DROPOUT", "HOLD LENGTH", 0.3,
       "One HDMI link channel loses lock and holds its last value for a run of pixels. CHANNEL: blue, green, "
       "red, all.", y="CHANNEL", ydef=0.0),
    fx("hsync", "HW", "MISSED HSYNC", "BLANKING SLIP", 0.3,
       "Line syncs are missed, so the line counter runs on: every line below a missed sync is displaced, plus "
       "the horizontal slip of the blanking."),
    fx("linebuf", "HW", "LINE BUFFER OVERRUN", "BUFFER SIZE", 0.5,
       "A scaler line buffer shorter than the line: writing wraps round and overwrites the start, and the "
       "reader lags behind.", y="READ LAG", ydef=0.3),
    fx("fields", "HW", "INTERLACE FIELD ERROR", "MODE", 0.0,
       "The two interlaced fields are mixed up. MODE: fields swapped, even field repeated, odd field repeated, "
       "field shifted one line."),
    fx("composite", "HW", "COMPOSITE DECODER PHASE ERROR", "SUBCARRIER", 0.3,
       "The picture is encoded into a composite colour signal (luma + chroma on a subcarrier) and decoded with "
       "the wrong subcarrier phase (AMOUNT): colour bleeding, rainbows and dot crawl from the decoder itself.",
       y="CHROMA GAIN", ydef=0.5),
    # AUDIO: DISTORT + FILTER
    fx("drive", "DIST", "WAVEFOLD", "BIAS", 0.5, "Wavefolding distortion: loud samples fold back over themselves."),
    fx("crush", "DIST", "BITCRUSH", "BITS", 0.5, "Lower sample rate (samples held) and fewer bits."),
    fx("smear", "DIST", "LOW-PASS", "RESONANCE", 0.5, "Resonant low-pass filter: smears and rings."),
    fx("edge", "DIST", "HIGH-PASS", "RESONANCE", 0.3, "Resonant high-pass filter: outlines."),
    fx("ring", "DIST", "RING MOD", "FREQUENCY", 0.5, "Samples multiplied by a sine wave: stripes and inversions."),
    # AUDIO: MODULATE
    fx("phaser", "MOD", "PHASER", "RATE", 0.35, "Audacity's phaser: 4 all-pass stages with feedback, swept."),
    fx("wah", "MOD", "WAHWAH", "RATE", 0.5, "Audacity's wahwah: a swept resonant filter."),
    fx("wobble", "MOD", "VIBRATO", "RATE", 0.5, "A delay swept by a sine wave: wavy warp."),
    fx("tape", "MOD", "VARISPEED", "FLUTTER", 0.4, "Playback speed wanders, so the stream stretches and slides."),
    # AUDIO: TIME + BUFFER
    fx("echo", "TIME", "ECHO", "DELAY", 0.5, "Audacity's echo: delayed copies fed back."),
    fx("reverb", "TIME", "REVERB", "ROOM SIZE", 0.5, "Many small delayed copies: diffuse ghosts."),
    fx("stutter", "TIME", "REPEAT CHUNKS", "CHUNK SIZE", 0.7, "Chunks of the stream are replaced by the chunk before them."),
    fx("scatter", "TIME", "COPY RANDOM CHUNKS", "CHUNK SIZE", 0.5, "Chunks are overwritten with copies from random places."),
    fx("reverse", "TIME", "REVERSE CHUNKS", "CHUNK SIZE", 0.75, "Chunks of the stream are played backwards."),
    fx("sort", "TIME", "SORT SAMPLES", "BLOCK SIZE", 0.5, "In each block, the samples above a threshold are sorted."),
    # FFT
    fx("fshift", "FFT", "SHIFT FREQUENCIES", "UP / DOWN", 0.7, "FFT bins moved up (right half of the knob) or down."),
    fx("fblur", "FFT", "BLUR SPECTRUM", "WIDTH", 0.5, "Neighbouring FFT bin magnitudes averaged."),
    fx("ffreeze", "FFT", "FREEZE SPECTRUM", "KEEP PHASE", 0.0, "FFT magnitudes held from earlier frames. 100% = frozen."),
    fx("fphase", "FFT", "ZERO PHASES", "RANDOMIZE", 0.0, "FFT phases pulled to zero (or to random with RANDOMIZE)."),
    fx("vocode", "FFT", "VOCODE BY 2ND SOURCE", "SMOOTHING", 0.3,
       "FFT magnitudes taken from the 2nd source, phases from this one."),
    # OTHER STREAMS
    fx("xor2", "MIX", "XOR WITH 2ND SOURCE", "BAND SIZE", 0.6, "The bytes are XORed with the 2nd source's bytes."),
    fx("mul2", "MIX", "MULTIPLY BY 2ND SOURCE", "OFFSET", 0.0, "Samples multiplied by the 2nd source's samples (ring mod)."),
    fx("add2", "MIX", "ADD 2ND SOURCE", "OFFSET", 0.0, "The 2nd source's samples added in."),
    fx("chdelay", "MIX", "DELAY ONE CHANNEL", "WHICH CHANNEL", 1.0, "One channel is read from further along the stream."),
    fx("chswap", "MIX", "SWAP CHANNELS", "BAND SIZE", 0.5, "Channels swap places in bands of the stream."),
    fx("audmod", "MIX", "AUDIO MOVES KNOBS", "SMOOTHING", 0.3,
       "The loudness of the audio input turns every active effect up and down."),
    fx("audmix", "MIX", "MIX AUDIO INTO DATA", "STRETCH", 0.5, "The audio input's samples are added into the stream."),
    fx("soundloop", "MIX", "SOUND CARD LOOP", "LINES COVERED", 0.2,
       "A strip of the stream is played out of the sound card, and what comes back in is written over it. "
       "Patch the output through pedals into the input."),
    # CORRUPT COMPRESSED VIDEO
    fx("jpeg", "CODEC", "JPEG BYTE CORRUPTION", "JPEG QUALITY", 0.5,
       "Each frame is JPEG-encoded, bytes in the compressed image data are overwritten, then it's decoded."),
    fx("h264drop", "CODEC", "H.264 DROP KEYFRAMES", "KEYFRAME GAP", 0.3,
       "The video is H.264-encoded and keyframes are thrown away, so motion is painted onto old pictures (datamosh)."),
    fx("h264rep", "CODEC", "H.264 REPEAT FRAMES", "REPEATS", 0.3,
       "H.264 motion frames are sent several times over, so movement smears and blooms."),
    # BETWEEN FRAMES
    fx("melt", "FRAME", "KEEP OLD BYTES", "DRIP", 0.4,
       "Where a sample barely changed since last frame, last frame's value is kept, shifted down."),
    fx("trails", "FRAME", "VIDEO FEEDBACK", "ZOOM", 0.5, "The last output is drawn under the new one, zoomed (centre = none)."),
]
IDS = [e["id"] for e in EFFECTS]
BY_ID = {e["id"]: e for e in EFFECTS}

GPU_ONLY = {"trails"}                                             # done in the composite pass
CPU_STAGE = {"jpeg", "h264drop", "h264rep", "audmod"}             # done on the CPU / in ffmpeg
READ_SIDE = {"skip", "split", "bitdelay", "xorold", "xor2", "addrstuck", "addrswap", "addrbridge", "addraudio",
             "datalow", "datahigh"}                                # done inside decode
BYTE_SIDE = {"xor", "rotbits", "replace", "swapnib", "graycode", "shiftbits", "xorcount", "bayer",
             "randdither"}                                         # done inside encode
EDITS = {"insert", "delete", "wordpad", "dropnth", "dupnth"}
SHOW_SIDE = {"pixfmt", "palette", "tmdserr", "tmdsdrop", "hsync", "linebuf", "fields",
             "composite"}                                          # done when packing bytes into pixels
PIXFMTS = ["RGBA", "BGR", "RGB565", "GRAY8", "RGB332", "YUV"]
PALETTES = ["rainbow", "VGA", "thermal", "cycling"]
SPECTRAL = {"fshift", "fblur", "ffreeze", "fphase", "vocode"}
NEEDS_SRC2 = {"xor2", "mul2", "add2", "vocode"}
NEEDS_HIST = {"bitdelay", "xorold"}
NEEDS_AUDIO = {"audmix", "soundloop", "audmod", "addraudio"}

# GPU sample passes, in chain order.
CHAIN = ["skew", "slip", "jitter", "mul2", "add2", "audmix", "soundloop", "crush", "smear", "edge", "ring",
         "phaser", "wah", "wobble", "tape", "echo", "reverb", "stutter", "scatter", "reverse", "sort",
         "spectral", "chdelay", "chswap", "diffuse", "melt"]
SLOT = {name: i for i, name in enumerate(IDS)}                    # 2 vec4 per effect in the uniform block
SLOT["bitdelay_d"] = len(IDS)
FX_VEC4 = 2 * (len(SLOT) + 4)                                     # size of the uniform fx array                                     # per-bit frame delays

RESOLUTIONS = ["1920x1080", "1280x720", "960x540", "640x360", "320x180"]

GLOBALS = {
    "enc": "ulaw",        # how the bytes are read as samples
    "enc_out": "same",    # how the samples are written back
    "channels": 3,        # 1 = one stream, 2 = alternate samples are L/R, 3 = every third sample (R, G, B)
    "bytes": "rgb",       # rgb = bend R,G,B bytes; yuv = bend the Y,U,Y,V bytes (4:2:2) a capture card sends
    "drift": True,        # treat the video as one endless stream so effects move between frames
    "mix": 1.0,
    "res": "1920x1080",
    "pixel": False,
    "freeze": False,
    "src2": "",           # 2nd source (file or device)
    "audio_in": "",       # PipeWire/Pulse source name ('' = default)
}

import os
CHUNK = int(os.environ.get("BUMMY_CHUNK", 1024))   # samples per GPU thread in the recursive filters (multiple of 32)
TAPS = 16          # reverb taps (each one is a full read of the frame, so they are the cost)
HMAX = 16          # frames of input history kept for BIT PLANE DELAY / XOR WITH OLD FRAME
FFT_N = 512
AUDIO_N = 4096     # audio samples handed to the GPU each frame


def defaults():
    P = dict(GLOBALS)
    for e in EFFECTS:
        P[e["id"]] = 0.0
        P[e["id"] + "_x"] = e["xdef"]
        if e["y"]:
            P[e["id"] + "_y"] = e["ydef"]
    return P


def lerp(a, b, t):
    return a + (b - a) * t


def exp_lerp(a, b, t):
    return math.exp(lerp(math.log(a), math.log(b), t))


def fold(y):
    y = y - 1
    y = y - 4 * np.floor(y / 4)
    return np.abs(y - 2) - 1


def lfo_period(x, L, N):
    """LFO period in samples: knob 0 = slow (spans frames), 1 = fast (inside one line)."""
    return exp_lerp(N * 4, L * 0.25, x)


def warmup(memory):
    """Samples a chunk re-runs before its own, so filter state matches the unbroken stream."""
    return int(min(2048, max(256, memory))) // 32 * 32


def out_codec(P):
    """The write codec, forced to the same sample width as the read codec."""
    w = P["enc_out"]
    if w == "same" or SAMPLE_BYTES.get(w) != SAMPLE_BYTES[P["enc"]]:
        return P["enc"]
    return w


class Layout:
    """How the frame's bytes become samples.

    Byte stream: the frame as a file would hold it (R,G,B,R,G,B... or Y,U,Y,V...).
    Samples: SB bytes each. Channels: sample s belongs to channel s % C. The GPU works on
    channel planes: index i = channel * PL + position.
    """

    def __init__(self, P, W, H):
        self.W, self.H = W, H
        self.yuv = P["bytes"] == "yuv"
        self.BPP = 2 if self.yuv else 3                    # bytes per pixel in the stream
        self.NB = W * H * self.BPP
        self.SB = SAMPLE_BYTES[P["enc"]]
        self.C = int(P["channels"]) if int(P["channels"]) in (1, 2, 3) else 3
        self.PL = (self.NB // self.SB) // self.C
        self.NS = self.PL * self.C                         # whole planes only
        self.L = max(1, (W * self.BPP) // (self.SB * self.C))   # samples per picture line, per channel
        self.rows = max(1, self.PL // self.L)
        self.unit = 3 if (self.C == 1 and self.SB == 1 and not self.yuv) else 1   # samples per pixel
        self.words = W * H if not self.yuv else self.NB // 4                         # u32 words of input


class Derived:
    """Everything the GPU needs for one frame, computed on the CPU."""

    def __init__(self, P, W, H, frame, hist_count=0):
        lay = Layout(P, W, H)
        self.lay = lay
        N, L, PL = lay.NS, lay.L, lay.PL
        self.N, self.L = N, L
        self.frame = frame
        base = frame * N if P["drift"] else 0
        self.fx = fx_ = np.zeros((FX_VEC4, 4), np.float32)
        g = P.get
        self.active = [n for n in CHAIN if n != "spectral" and g(n, 0) > 0]
        if any(g(n, 0) > 0 for n in SPECTRAL):
            order = {n: i for i, n in enumerate(CHAIN)}
            self.active.append("spectral")
            self.active.sort(key=lambda n: order[n])
        self.read_side = any(g(n, 0) > 0 for n in READ_SIDE) or g("drive", 0) > 0
        self.byte_side = any(g(n, 0) > 0 for n in BYTE_SIDE) or g("carry", 0) > 0 or out_codec(P) != P["enc"]
        self.edits = any(g(n, 0) > 0 for n in EDITS)
        self.show_side = any(g(n, 0) > 0 for n in SHOW_SIDE)
        self.dram = g("dram", 0) > 0

        def phase(period):
            return (base / period) % 1.0

        def put(name, a, b=(0, 0, 0, 0)):
            s = SLOT[name] * 2
            fx_[s] = a
            fx_[s + 1] = b

        # ---- read side
        a, x = g("skip"), g("skip_x")
        put("skip", (a, (round(a * a * lay.NB * 0.25) + round(x * 5)) % lay.NB, 0, 0))
        a, x = g("split"), g("split_x")
        o = max(1, round(a * a * W * 0.08))
        put("split", (a, x, round(o * math.cos(x * math.pi)), round(o * math.sin(x * math.pi))))
        a, x = g("bitdelay"), g("bitdelay_x")
        avail = max(0, min(HMAX - 1, hist_count - 1))
        d = [min(avail, round(a * 2 * lerp(7 - b, b, x))) for b in range(8)]
        put("bitdelay", (a, 0, 0, 0))
        put("bitdelay_d", tuple(d[:4]), tuple(d[4:]))
        a, x = g("xorold"), g("xorold_x")
        put("xorold", (a, min(avail, 1 + round(x * (HMAX - 2))), 0, 0))
        a, x = g("xor2"), g("xor2_x")
        per = exp_lerp(lay.NB * 1.5, L / 6, x)
        put("xor2", (a, per, phase(per), a))

        # ---- samples
        a, x = g("skew"), g("skew_x")
        put("skew", (a, x, max(0.02, a * a * 30 * (0.2 + 1.6 * x) * L / (W * 3)), 0))
        a, x = g("slip"), g("slip_x")
        put("slip", (a, x, (math.floor(frame * a * a * lay.rows * 0.06) * L + math.floor(frame * a * x * 9)) % PL, 0))
        a, x = g("jitter"), g("jitter_x")
        put("jitter", (a, x, 0.03 + 0.97 * x * x, math.floor(a * L * 0.35)))
        a, x = g("mul2"), g("mul2_x")
        put("mul2", (a, round(x * PL) % PL, 0, 0))
        a, x = g("add2"), g("add2_x")
        put("add2", (a, round(x * PL) % PL, 0, 0))
        a, x = g("audmix"), g("audmix_x")
        put("audmix", (a, exp_lerp(1, L * 4, x), AUDIO_N, 0))
        a, x = g("soundloop"), g("soundloop_x")
        lines = max(1, round(exp_lerp(1, lay.rows, x)))
        span = min(PL, lines * L)
        put("soundloop", (a, span, AUDIO_N, 0))
        self.loop_span = span

        a, x = g("crush"), g("crush_x")
        Hd = 1 + math.floor(a * a * 40)
        bits = max(1, round(8 - a * x * 7.5))
        put("crush", (a, Hd, 2 ** (bits - 1), (base // lay.unit) % Hd))
        a, x = g("smear"), g("smear_x")
        fc = 0.45 * (1 - a) ** 2.5 + 0.004
        gg, k = math.tan(math.pi * min(0.49, fc)), 2 - 1.96 * x
        put("smear", (a, gg, k, warmup(8 / (gg * k + 1e-6))), (0, 1, 0, 0))
        a, x = g("edge"), g("edge_x")
        fc = 0.003 + 0.2 * a * a
        gg, k = math.tan(math.pi * min(0.49, fc)), 2 - 1.96 * x
        put("edge", (a, gg, k, warmup(8 / (gg * k + 1e-6))), (1, a * a * 2.5, 1 - a, 0))
        a, x = g("ring"), g("ring_x")
        per = exp_lerp(N * 2, L / 24, x)
        put("ring", (a, per, phase(per), 0))
        a, x = g("phaser"), g("phaser_x")
        per = lfo_period(x, L, N)
        put("phaser", (a, 255 * (0.35 + 0.65 * a), 0.9 * a, per), (phase(per), int(os.environ.get("BUMMY_WU", 1024)), 0, 0))
        a, x = g("wah"), g("wah_x")
        per = lfo_period(x, L, N)
        put("wah", (a, 0.3 + 0.7 * a, 1 + 7 * a, per), (phase(per), int(os.environ.get("BUMMY_WU", 1024)), 0, 0))
        a, x = g("wobble"), g("wobble_x")
        per = L * exp_lerp(120, 0.8, x)
        put("wobble", (a, a * (L / lay.unit) * 0.05, per, phase(per)))
        a, x = g("tape"), g("tape_x")
        p1, p2 = exp_lerp(N * 2, L * 2, x), L * 0.37
        put("tape", (a, a * a * L * 1.5, p1, phase(p1)), (a * x * L * 0.015, p2, phase(p2), 0))
        a, x = g("echo"), g("echo_x")
        D = int(min(N - 1, max(1, round(exp_lerp(3, N * 0.75, x)))))
        decay = 0.8 * a
        K = 1 if decay <= 0 else int(min(64, math.ceil(math.log(0.004) / math.log(decay)) + 1))
        put("echo", (a, D, decay, K))
        a, x = g("reverb"), g("reverb_x")
        put("reverb", (a, TAPS, a * 0.9, 1 - a * 0.45))
        self.taps = reverb_taps(x, L)
        a, x = g("stutter"), g("stutter_x")
        put("stutter", (a, max(3, round(exp_lerp(L / 8, L * 24, x))), 0.65 * a, 0))
        a, x = g("scatter"), g("scatter_x")
        put("scatter", (a, max(3, round(exp_lerp(L / 16, L * 12, x))), min(1.0, a * a * 0.5), 0))
        a, x = g("reverse"), g("reverse_x")
        put("reverse", (a, max(3, round(exp_lerp(L / 8, L * 24, x))), 0.6 * a, 0))
        a, x = g("sort"), g("sort_x")
        put("sort", (a, 1 - 2 * a, 2 ** round(lerp(4, 8, x)), 0))
        # FFT
        a, x = g("fshift"), g("fshift_x")
        put("fshift", (a, round(a * a * 64) * (1 if x >= 0.5 else -1), 0, 0))
        a, x = g("fblur"), g("fblur_x")
        put("fblur", (a, 1 + round(x * 15), 0, 0))
        put("ffreeze", (g("ffreeze"), g("ffreeze_x"), 0, 0))
        put("fphase", (g("fphase"), g("fphase_x"), 0, 0))
        put("vocode", (g("vocode"), g("vocode_x"), 0, 0))
        # channels
        a, x = g("chdelay"), g("chdelay_x")
        put("chdelay", (a, round(a * a * PL * 0.25), min(lay.C - 1, round(x * (lay.C - 1))), 0))
        a, x = g("chswap"), g("chswap_x")
        per = exp_lerp(N * 1.5, L / 4, x)
        put("chswap", (a, per, phase(per), a))
        a, x = g("melt"), g("melt_x")
        drip = (round(x * 3) * L + (lay.unit if x > 0.05 else 0)) % max(1, N)
        put("melt", (a, a * a * 1.2, drip, 0))

        # ---- written bytes
        a, x = g("xor"), g("xor_x")
        masks = [0x01, 0x03, 0x07, 0x0F, 0x1F, 0x3F, 0x7F, 0x80, 0xFF]
        per = exp_lerp(lay.NB * 1.5, L / 6, x)
        put("xor", (a, per, phase(per), 0.2 + 0.6 * a), (masks[min(8, int(a * 9))], 0, 0, 0))
        a, x = g("rotbits"), g("rotbits_x")
        per = exp_lerp(lay.NB * 1.5, L / 6, x)
        put("rotbits", (a, per, phase(per), 0.2 + 0.8 * a), (1 + min(6, int(a * 7)), 0, 0, 0))
        a, x = g("carry"), g("carry_x")
        per = exp_lerp(lay.NB * 1.5, L / 6, x)
        put("carry", (a, per, phase(per), 0.25 + 0.75 * a), (1 + round(a * 126), 0, 0, 0))
        a, x, y = g("replace"), g("replace_x"), g("replace_y", 0.0)
        put("replace", (a, round(x * 255), round(y * 255), round(a * a * 64)))
        a, x = g("insert"), g("insert_x")
        put("insert", (a, a * a * 6e-5, 1 + round(x * x * 47), (frame // 15) & 0xFFFF))
        a, x = g("delete"), g("delete_x")
        put("delete", (a, a * a * 6e-5, 1 + round(x * x * 47), (frame // 15) & 0xFFFF))
        a, x = g("wordpad"), g("wordpad_x")
        put("wordpad", (a, round(x * 255), a, 0))
        for name in ("swapnib", "graycode"):
            a, x = g(name), g(name + "_x")
            per = exp_lerp(lay.NB * 1.5, L / 6, x)
            put(name, (a, per, phase(per), 0.15 + 0.85 * a))
        a, x = g("shiftbits"), g("shiftbits_x")
        put("shiftbits", (a, 1 + min(6, int(a * 7)), 1 if x >= 0.5 else 0, 0))
        a, x = g("xorcount"), g("xorcount_x")
        per = exp_lerp(lay.NB * 1.5, L / 2, 0.5)
        put("xorcount", (a, per, phase(per), 0.15 + 0.85 * a), (exp_lerp(1 / (L * 2), 1.0, x), 0, 0, 0))
        for name in ("dropnth", "dupnth"):
            a, x = g(name), g(name + "_x")
            put(name, (a, 2 + round(x * x * L * 4), a, 0))
        a, x = g("bayer"), g("bayer_x")
        put("bayer", (a, max(1, round(8 - a * 7)), 1 + min(2, int(x * 3)), 0))
        a, x = g("randdither"), g("randdither_x")
        put("randdither", (a, max(1, round(8 - a * 7)), x, 0))
        a, x = g("diffuse"), g("diffuse_x")
        put("diffuse", (a, round(exp_lerp(48, 1, a)), 0.5 + 0.5 * x, 512))
        a, x = g("pixfmt"), g("pixfmt_x")
        per = exp_lerp(H * 1.5, 4, 0.5)
        put("pixfmt", (a, min(len(PIXFMTS) - 1, int(x * len(PIXFMTS))), per, phase(per)))
        # ---- hardware faults
        nbits = max(1, (lay.NB - 1).bit_length())
        bit = lambda v: min(nbits - 1, int(v * nbits))
        per = exp_lerp(lay.NB * 1.5, lay.NB / 64, 0.5)
        a, x, y = g("addrstuck"), g("addrstuck_x"), g("addrstuck_y", 0)
        put("addrstuck", (a, per, phase(per), a), (bit(x), 1 if y >= 0.5 else 0, 0, 0))
        for name in ("addrswap", "addrbridge"):
            a, x, y = g(name), g(name + "_x"), g(name + "_y", 0.7)
            put(name, (a, per, phase(per), a), (bit(x), bit(y), 0, 0))
        a, x = g("addraudio"), g("addraudio_x")
        put("addraudio", (a, bit(x), 0.6 - 1.2 * a, 0))
        for name in ("datalow", "datahigh"):
            a, x, y = g(name), g(name + "_x"), g(name + "_y", 1.0)
            put(name, (a, per, phase(per), a), (min(7, int(x * 8)), min(3, int(y * 4)), 0, 0))
        a, x = g("dram"), g("dram_x")
        put("dram", (a, exp_lerp(2, 900, x), 0, (frame // 4) & 0xFFFF))
        a, x, y = g("tmdserr"), g("tmdserr_x"), g("tmdserr_y", 1.0)
        put("tmdserr", (a, a * a * 0.35, 1 + round(x * x * 96), min(3, int(y * 4))))
        a, x, y = g("tmdsdrop"), g("tmdsdrop_x"), g("tmdsdrop_y", 0.0)
        put("tmdsdrop", (a, a * a * 0.5, 4 + round(x * x * W * 2), min(3, int(y * 4))))
        a, x = g("hsync"), g("hsync_x")
        put("hsync", (a, 0, 0, 0))
        self.hsync_rows = None
        if a > 0:
            rnd = random.Random(frame * 7919 + 13)
            slip = round(x * W * 0.5)
            off, rows = 0, np.zeros(H, np.int32)
            for r in range(H):
                rows[r] = off
                if rnd.random() < a * a * 0.04:
                    off += W + slip
            self.hsync_rows = rows
        a, x, y = g("linebuf"), g("linebuf_x"), g("linebuf_y", 0.3)
        perr = exp_lerp(H * 1.5, 8, 0.4)
        Lb = max(8, round(W * (0.1 + 0.85 * x)))           # READ LAG is in buffer lengths: past 1, it overruns
        put("linebuf", (a, Lb, round(Lb * (0.5 + 3.0 * y)), 0), (perr, phase(perr), 0, 0))
        a, x = g("fields"), g("fields_x")
        put("fields", (a, min(3, int(x * 4)), perr, phase(perr)))
        a, x, y = g("composite"), g("composite_x", 0.3), g("composite_y", 0.5)
        put("composite", (a, 2 + round(x * 6), y * 2.0, 0))

        a, x = g("palette"), g("palette_x")
        put("palette", (a, min(len(PALETTES) - 1, int(x * len(PALETTES))), (frame * 2) % 256, 0))

        # ---- WAVEFOLD: folded into the decode table for 8-bit codecs, done in the shader for 16-bit
        self.enc = P["enc"]
        a = g("drive")
        gdr = 1 + 11 * a * math.sqrt(a)
        bias = (g("drive_x") - 0.5) * 1.5 * a
        put("drive", (a, gdr, bias, 0))
        if lay.SB == 1:
            dec = decode_table(P["enc"]).astype(np.float64)
            if a > 0:
                dec = fold((dec + bias) * gdr)
            self.decode = dec.astype(np.float32)
        else:
            self.decode = np.zeros(256, np.float32)


_TAP_CACHE = {}


def reverb_taps(x, L):
    """Sparse random taps with an exponential decay: a diffuse reverb that runs in parallel.
    ROOM SIZE runs from a fraction of a line (smear) to dozens of lines (ghosts hanging below)."""
    key = (round(x, 4), L)
    if key not in _TAP_CACHE:
        rnd = random.Random(1234)
        span = exp_lerp(L / 6, L * 60, x)
        taps = np.zeros((TAPS, 2), np.float32)
        for k in range(TAPS):
            d = span * ((k + rnd.random()) / TAPS) ** 1.6 + 1
            taps[k] = (round(d), (1 if rnd.random() < 0.8 else -1) * math.exp(-2.0 * d / span))
        taps[:, 1] *= 1.0 / np.abs(taps[:, 1]).sum()
        _TAP_CACHE[key] = taps
    return _TAP_CACHE[key]


def randomize(P, rnd=random):
    """Turn on a few effects at random strengths: a starting point to play from."""
    for eid in IDS:
        P[eid] = 0.0
    pool = [e for e in IDS if e not in CPU_STAGE and e not in NEEDS_SRC2 and e not in NEEDS_AUDIO]
    for eid in rnd.sample(pool, rnd.randint(2, 4)):
        P[eid] = round(rnd.uniform(0.25, 1.0), 2)
        P[eid + "_x"] = round(rnd.random(), 2)
    return P
