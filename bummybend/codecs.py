"""G.711 U-Law / A-Law and unsigned 8-bit PCM, as lookup tables.

decode_table(name) -> float32[256]: byte -> sample in [-1, 1)
encode_table(name) -> uint32[65536]: 16-bit sample + 32768 -> nearest byte
"""
from functools import lru_cache

import numpy as np

# 8-bit codecs go through lookup tables; 16-bit ones are decoded in the shader.
CODECS = {"ulaw": "U-Law (8-bit)", "alaw": "A-Law (8-bit)", "pcm": "unsigned 8-bit", "s8": "signed 8-bit",
          "s16le": "signed 16-bit little-endian", "s16be": "signed 16-bit big-endian"}
SAMPLE_BYTES = {"ulaw": 1, "alaw": 1, "pcm": 1, "s8": 1, "s16le": 2, "s16be": 2}


def _ulaw2lin(u):
    u = ~u & 0xFF
    t = ((u & 0x0F) << 3) + 0x84
    t <<= (u & 0x70) >> 4
    return (0x84 - t) if (u & 0x80) else (t - 0x84)


def _alaw2lin(a):
    a ^= 0x55
    t = (a & 0x0F) << 4
    seg = (a & 0x70) >> 4
    if seg == 0:
        t += 8
    elif seg == 1:
        t += 0x108
    else:
        t += 0x108
        t <<= seg - 1
    return t if (a & 0x80) else -t


@lru_cache(None)
def linear_values(name):
    if name == "ulaw":
        lin = [_ulaw2lin(i) for i in range(256)]
    elif name == "alaw":
        lin = [_alaw2lin(i) for i in range(256)]
    elif name == "s8":
        lin = [((i ^ 0x80) - 128) * 256 for i in range(256)]
    else:
        lin = [(i - 128) * 256 for i in range(256)]
    return np.array(lin, dtype=np.int32)


@lru_cache(None)
def decode_table(name):
    return (linear_values(name) / 32768.0).astype(np.float32)


@lru_cache(None)
def encode_table(name):
    lin = linear_values(name)
    order = np.lexsort((np.arange(256), lin))        # bytes sorted by their linear value
    vals = lin[order].astype(np.int64)
    v = np.arange(-32768, 32768, dtype=np.int64)
    k = np.clip(np.searchsorted(vals, v), 1, 255)    # neighbours k-1, k
    lo, hi = vals[k - 1], vals[k]
    # ties go to the higher neighbour, matching a forward scan with <=
    pick = np.where(np.abs(hi - v) <= np.abs(lo - v), k, k - 1)
    pick = np.where(v <= vals[0], 0, pick)
    # equal linear values: the scan moves on to the last byte with that value
    last = {}
    for idx in range(256):
        last[int(vals[idx])] = idx
    remap = np.array([last[int(vals[i])] for i in range(256)])
    return order[remap[pick]].astype(np.uint32)
