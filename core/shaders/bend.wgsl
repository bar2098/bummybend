// The bend pipeline: every effect, as compute passes over the frame's bytes and samples.
// `SF` is the stored sample type; the engine prepends `alias SF = f32;` or, where the GPU has it,
// `enable f16; alias SF = f16;` (half the memory traffic). All maths is f32 either way.
const SKEW: u32 = 0u;
const SLIP: u32 = 1u;
const SKIP: u32 = 2u;
const JITTER: u32 = 3u;
const SPLIT: u32 = 4u;
const BITDELAY: u32 = 5u;
const XOROLD: u32 = 6u;
const XOR: u32 = 7u;
const ROTBITS: u32 = 8u;
const CARRY: u32 = 9u;
const REPLACE: u32 = 10u;
const INSERT: u32 = 11u;
const DELETE: u32 = 12u;
const WORDPAD: u32 = 13u;
const SWAPNIB: u32 = 14u;
const GRAYCODE: u32 = 15u;
const SHIFTBITS: u32 = 16u;
const XORCOUNT: u32 = 17u;
const DROPNTH: u32 = 18u;
const DUPNTH: u32 = 19u;
const BAYER: u32 = 20u;
const RANDDITHER: u32 = 21u;
const DIFFUSE: u32 = 22u;
const PIXFMT: u32 = 23u;
const PALETTE: u32 = 24u;
const ADDRSTUCK: u32 = 25u;
const ADDRSWAP: u32 = 26u;
const ADDRBRIDGE: u32 = 27u;
const ADDRAUDIO: u32 = 28u;
const DATALOW: u32 = 29u;
const DATAHIGH: u32 = 30u;
const DRAM: u32 = 31u;
const TMDSERR: u32 = 32u;
const TMDSDROP: u32 = 33u;
const HSYNC: u32 = 34u;
const LINEBUF: u32 = 35u;
const FIELDS: u32 = 36u;
const COMPOSITE: u32 = 37u;
const DRIVE: u32 = 38u;
const CRUSH: u32 = 39u;
const SMEAR: u32 = 40u;
const EDGE: u32 = 41u;
const RING: u32 = 42u;
const PHASER: u32 = 43u;
const WAH: u32 = 44u;
const WOBBLE: u32 = 45u;
const TAPE: u32 = 46u;
const ECHO: u32 = 47u;
const REVERB: u32 = 48u;
const STUTTER: u32 = 49u;
const SCATTER: u32 = 50u;
const REVERSE: u32 = 51u;
const SORT: u32 = 52u;
const FSHIFT: u32 = 53u;
const FBLUR: u32 = 54u;
const FFREEZE: u32 = 55u;
const FPHASE: u32 = 56u;
const VOCODE: u32 = 57u;
const XOR2: u32 = 58u;
const MUL2: u32 = 59u;
const ADD2: u32 = 60u;
const CHDELAY: u32 = 61u;
const CHSWAP: u32 = 62u;
const AUDMOD: u32 = 63u;
const AUDMIX: u32 = 64u;
const SOUNDLOOP: u32 = 65u;
const JPEG: u32 = 66u;
const H264DROP: u32 = 67u;
const H264REP: u32 = 68u;
const MELT: u32 = 69u;
const TRAILS: u32 = 70u;
const BITDELAY_D: u32 = 71u;
const LUT_ENC: u32 = 256u;
const LUT_TAPS: u32 = 65792u;
const HMAX: u32 = 16u;
const LUT_ROWS: u32 = 65824u;
const FXN: u32 = 152u;
const AUDIO_N: u32 = 4096u;
const TAU: f32 = 6.283185307179586;
const PI: f32 = 3.141592653589793;

struct Params {
  W: u32, H: u32, N: u32, L: u32,          // N = samples, L = samples per picture line in one channel
  rows: u32, unit: u32, C: u32, frame: u32,
  np: u32, drift: u32, meltOk: u32, CK: u32, // np = samples per channel plane, CK = filter chunk
  NB: u32, SB: u32, yuv: u32, be: u32,      // bytes per frame, bytes per sample, YUV mode, read as big-endian
  hhead: u32, hcount: u32, words: u32, nblk: u32,   // history ring, u32 words per input frame, scan blocks
  nspec: u32, loopStart: u32, beOut: u32, pad2: u32,   // beOut: written as big-endian
  fx: array<vec4f, FXN>,
};

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> src: array<SF>;
@group(0) @binding(2) var<storage, read_write> dst: array<SF>;
@group(0) @binding(3) var<storage, read> inpix: array<u32>;
@group(0) @binding(4) var<storage, read_write> outpix: array<u32>;
@group(0) @binding(5) var<storage, read> lut: array<u32>;
@group(0) @binding(6) var<storage, read> echoPrev: array<SF>;
@group(0) @binding(7) var<storage, read> meltMem: array<SF>;
@group(0) @binding(8) var<storage, read> bsrc: array<u32>;
@group(0) @binding(9) var<storage, read_write> bdst: array<u32>;
@group(0) @binding(10) var<storage, read_write> scanW: array<u32>;
@group(0) @binding(11) var<storage, read_write> scanB: array<u32>;
@group(0) @binding(12) var<storage, read> hist: array<u32>;
@group(0) @binding(13) var<storage, read> inpix2: array<u32>;
@group(0) @binding(14) var<storage, read> src2: array<SF>;
@group(0) @binding(15) var<storage, read> slipPrev: array<SF>;
@group(0) @binding(16) var<storage, read_write> specMem: array<f32>;
@group(0) @binding(17) var<storage, read> audio: array<f32>;
@group(0) @binding(18) var<storage, read_write> fftT: array<f32>;
@group(0) @binding(19) var<storage, read_write> dramMem: array<u32>;

fn A(slot: u32) -> vec4f { return P.fx[2u * slot]; }
fn B(slot: u32) -> vec4f { return P.fx[2u * slot + 1u]; }

// LFO position: inside the channel plane, so all channels move together
fn lpos(i: u32) -> f32 { return f32(i % P.np); }

fn wrapi(v: i32, n: i32) -> u32 { var r = v % n; if (r < 0) { r += n; } return u32(r); }

fn pcg(v: u32) -> u32 {
  let s = v * 747796405u + 2891336453u;
  let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
  return (w >> 22u) ^ w;
}
// random per frame
fn rnd(salt: u32, k: u32) -> f32 { return f32(pcg(pcg(P.frame * 9781u + salt) ^ k) >> 8u) / 16777216.0; }
// random with an explicit seed (stable while the seed is)
fn rnds(salt: u32, seed: u32, k: u32) -> f32 { return f32(pcg(pcg(seed * 7919u + salt) ^ k) >> 8u) / 16777216.0; }

fn band(slot: u32, pos: f32) -> bool {
  let a = A(slot);
  return (1.0 + cos(TAU * (a.z + pos / a.y))) * 0.5 < a.w;
}

fn foldf(y0: f32) -> f32 { var y = y0 - 1.0; y = y - 4.0 * floor(y / 4.0); return abs(y - 2.0) - 1.0; }

// ---- reading bytes ----------------------------------------------------------------
fn wb(w: u32, b: u32) -> u32 { return (w >> (8u * b)) & 255u; }
// byte k of a frame's byte stream (R,G,B,R,G,B... or Y,U,Y,V...)
fn inByte(k: u32) -> u32 {
  if (P.yuv == 1u) { return wb(inpix[k / 4u], k % 4u); }
  return wb(inpix[k / 3u], k % 3u);
}
fn in2Byte(k: u32) -> u32 {
  if (P.yuv == 1u) { return wb(inpix2[k / 4u], k % 4u); }
  return wb(inpix2[k / 3u], k % 3u);
}
fn histByte(slot: u32, k: u32) -> u32 {
  let o = slot * P.words;
  if (P.yuv == 1u) { return wb(hist[o + k / 4u], k % 4u); }
  return wb(hist[o + k / 3u], k % 3u);
}

// frame-store address line faults: the address the RAM actually sees
fn swapBits(a: u32, i: u32, j: u32) -> u32 {
  let bi = (a >> i) & 1u; let bj = (a >> j) & 1u;
  return (a & ~((1u << i) | (1u << j))) | (bj << i) | (bi << j);
}
fn addrFault(k0: u32) -> u32 {
  var a = k0;
  let fk = f32(k0);
  if (A(ADDRSTUCK).x > 0.0 && band(ADDRSTUCK, fk)) {
    let m = 1u << u32(B(ADDRSTUCK).x);
    a = select(a & ~m, a | m, B(ADDRSTUCK).y > 0.5);
  }
  if (A(ADDRSWAP).x > 0.0 && band(ADDRSWAP, fk)) { a = swapBits(a, u32(B(ADDRSWAP).x), u32(B(ADDRSWAP).y)); }
  if (A(ADDRBRIDGE).x > 0.0 && band(ADDRBRIDGE, fk)) {
    let i = u32(B(ADDRBRIDGE).x); let j = u32(B(ADDRBRIDGE).y);
    let v = ((a >> i) & (a >> j)) & 1u;                     // shorted pins: the low one wins
    a = (a & ~((1u << i) | (1u << j))) | (v << i) | (v << j);
  }
  let au = A(ADDRAUDIO);
  if (au.x > 0.0) {                                        // audio sample at this pixel's moment in the frame
    let t = AUDIO_N - 800u + min(799u, u32(fk / f32(P.NB) * 800.0));
    let m = 1u << u32(au.y);
    a = select(a & ~m, a | m, audio[t] > au.z);
  }
  return a % P.NB;
}

// data bus faults: one bit stuck on one channel's bytes
fn dataFault(k: u32, b0: u32) -> u32 {
  var b = b0;
  var ch = k % 3u;
  if (P.yuv == 1u) { let r = k % 4u; ch = select(select(2u, 1u, r == 1u), 0u, (r & 1u) == 0u); }
  let fk = f32(k);
  if (A(DATALOW).x > 0.0 && band(DATALOW, fk)) {
    let c = u32(B(DATALOW).y);
    if (c == 3u || c == ch) { b = b & ~(1u << u32(B(DATALOW).x)); }
  }
  if (A(DATAHIGH).x > 0.0 && band(DATAHIGH, fk)) {
    let c = u32(B(DATAHIGH).y);
    if (c == 3u || c == ch) { b = b | (1u << u32(B(DATAHIGH).x)); }
  }
  return b;
}

// the byte at stream position k, with every READ effect applied
fn readByte(k0: u32) -> u32 {
  var k = addrFault(k0);
  let sk = A(SKIP);
  if (sk.x > 0.0) { k = (k + u32(sk.y)) % P.NB; }
  let sp = A(SPLIT);
  if (sp.x > 0.0 && P.yuv == 0u) {
    let c = k % 3u; let p = k / 3u; let kk = i32(c) - 1;
    let x = wrapi(i32(p % P.W) + kk * i32(sp.z), i32(P.W));
    let y = wrapi(i32(p / P.W) + kk * i32(sp.w), i32(P.H));
    k = (y * P.W + x) * 3u + c;
  }
  var b = 0u;
  if (A(BITDELAY).x > 0.0 && P.hcount > 0u) {
    let d0 = A(BITDELAY_D); let d1 = B(BITDELAY_D);
    for (var bit = 0u; bit < 8u; bit++) {
      var d = 0.0;
      if (bit < 4u) { d = d0[bit]; } else { d = d1[bit - 4u]; }
      let slot = (P.hhead + HMAX - u32(d)) % HMAX;
      b = b | (histByte(slot, k) & (1u << bit));
    }
  } else { b = inByte(k); }
  b = dataFault(k, b);
  let xo = A(XOROLD);
  if (xo.x > 0.0 && P.hcount > 1u && rnds(51u, P.frame / 8u, k / 4096u) < xo.x) {
    b = b ^ histByte((P.hhead + HMAX - u32(xo.y)) % HMAX, k);
  }
  if (A(XOR2).x > 0.0 && band(XOR2, f32(k))) { b = b ^ in2Byte(k); }
  return b;
}

// working index i (channel plane c, position t) -> sample number in the stream
fn streamSample(i: u32) -> u32 { return (i % P.np) * P.C + i / P.np; }

fn sampleFromBytes(b0: u32, b1: u32) -> f32 {
  let v = select(b0 | (b1 << 8u), b1 | (b0 << 8u), P.be == 1u);
  return f32(bitcast<i32>(v << 16u) >> 16u) / 32768.0;
}

// 8-bit samples: one byte through the codec table
@compute @workgroup_size(256) fn decode(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  dst[i] = SF(bitcast<f32>(lut[readByte(streamSample(i))]));
}

// 16-bit samples take two passes: every byte is read (with the READ effects) into the byte buffer, then pairs
// become samples. readByte must not be called twice in one kernel: Adreno's shader compiler then returns 0 for
// one of the calls, and every sample loses a byte.
@compute @workgroup_size(256) fn readbytes(@builtin(global_invocation_id) g: vec3u) {
  let k = g.x; if (k >= P.NB) { return; }
  bdst[k] = readByte(k);
}
@compute @workgroup_size(256) fn decode16(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let s = streamSample(i);
  var f = sampleFromBytes(bsrc[2u * s], bsrc[2u * s + 1u]);
  let dr = A(DRIVE);
  if (dr.x > 0.0) { f = foldf((f + dr.z) * dr.y); }
  dst[i] = SF(f);
}

// the 2nd source, decoded plainly (into its own buffer)
@compute @workgroup_size(256) fn decode2(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let s = streamSample(i);
  if (P.SB == 1u) { dst[i] = SF(bitcast<f32>(lut[in2Byte(s)])); return; }
  dst[i] = SF(sampleFromBytes(in2Byte(2u * s), in2Byte(2u * s + 1u)));
}

// ---- READ (sample side) ---------------------------------------------------------------
@compute @workgroup_size(256) fn skew(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let base = (i / P.np) * P.np; let li = i % P.np;
  let row = li / P.L;
  let start = u32(floor(f32(row) * (f32(P.L) + A(SKEW).z)));
  dst[i] = SF(f32(src[base + (start + li % P.L) % P.np]));
}

// frames cut from (previous frame ++ this frame) at a drifting offset
@compute @workgroup_size(256) fn slip(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let base = (i / P.np) * P.np; let q = i % P.np + u32(A(SLIP).z);
  if (q < P.np) { dst[i] = SF(f32(slipPrev[base + q])); } else { dst[i] = SF(f32(src[base + q - P.np])); }
}

@compute @workgroup_size(256) fn jitter(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(JITTER); let p = a.z; let maxs = a.w;
  let row = i / P.L; let bnd = row / 12u;
  var s = 0u;
  if (rnd(11u, row) < p) { s = u32(rnd(12u, row) * maxs); }
  else if (rnd(13u, bnd) < p * 0.5) { s = u32(rnd(14u, bnd) * maxs); }
  dst[i] = SF(f32(src[(row * P.L + s + i % P.L) % P.N]));
}

// ---- OTHER STREAMS ------------------------------------------------------------------------
fn other(i: u32, off: u32) -> f32 { let base = (i / P.np) * P.np; return f32(src2[base + (i % P.np + off) % P.np]); }

@compute @workgroup_size(256) fn mul2(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(MUL2);
  dst[i] = SF(f32(src[i]) * mix(1.0, other(i, u32(a.y)) * 2.0, a.x));
}

@compute @workgroup_size(256) fn add2(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(ADD2);
  dst[i] = SF(f32(src[i]) + other(i, u32(a.y)) * a.x);
}

@compute @workgroup_size(256) fn audmix(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(AUDMIX);
  dst[i] = SF(f32(src[i]) + audio[u32(lpos(i) / a.y) % AUDIO_N] * a.x * 2.0);
}

// the strip that went out through the sound card comes back stretched over the same strip
@compute @workgroup_size(256) fn soundloop(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(SOUNDLOOP); let span = u32(a.y);
  let t = i % P.np;
  if (t >= P.loopStart && t < P.loopStart + span) {
    let k = AUDIO_N - 800u + ((t - P.loopStart) * 800u) / span;
    dst[i] = SF(mix(f32(src[i]), audio[min(k, AUDIO_N - 1u)] * 4.0, a.x));
  } else { dst[i] = SF(f32(src[i])); }
}

// 800 samples of the strip, resampled, for the sound card (written into scanB)
@compute @workgroup_size(256) fn loopgrab(@builtin(global_invocation_id) g: vec3u) {
  let n = g.x; if (n >= 800u) { return; }
  let span = u32(A(SOUNDLOOP).y);
  scanB[n] = bitcast<u32>(f32(src[P.loopStart + (n * span) / 800u]));
}

@compute @workgroup_size(256) fn chdelay(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(CHDELAY); let c = i / P.np; let t = i % P.np;
  if (c == u32(a.z)) { dst[i] = SF(f32(src[c * P.np + (t + u32(a.y)) % P.np])); } else { dst[i] = SF(f32(src[i])); }
}

@compute @workgroup_size(256) fn chswap(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let c = i / P.np; let t = i % P.np;
  if (band(CHSWAP, f32(t))) { dst[i] = SF(f32(src[(P.C - 1u - c) * P.np + t])); } else { dst[i] = SF(f32(src[i])); }
}

// ---- DISTORT + FILTER ----------------------------------------------------------------------
@compute @workgroup_size(256) fn crush(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(CRUSH); let H = u32(a.y); let lv = a.z; let pb = u32(a.w);
  let p = i / P.unit; let c = i % P.unit;
  let q = pb + p; let h0 = q - q % H;
  let hp = select(0u, h0 - pb, h0 >= pb);
  dst[i] = SF(round(f32(src[min(hp * P.unit + c, P.N - 1u)]) * lv) / lv);
}

@compute @workgroup_size(256) fn ring(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(RING);
  dst[i] = SF(f32(src[i]) * (1.0 - a.x + a.x * cos(TAU * (a.z + lpos(i) / a.y))));
}

// ---- MODULATE -----------------------------------------------------------------------------
@compute @workgroup_size(256) fn wobble(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(WOBBLE);
  let d = a.y * (1.0 + sin(TAU * (a.w + lpos(i) / a.z))) * 0.5;
  let di = u32(d); let f = d - f32(di);
  let n = i32(P.N);
  let r0 = wrapi(i32(i) - i32(di * P.unit), n);
  let r1 = wrapi(i32(r0) - i32(P.unit), n);
  dst[i] = SF(mix(f32(src[r0]), f32(src[r1]), f));
}

// the read head's speed wanders, so its position is the integral of a sine
@compute @workgroup_size(256) fn tape(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(TAPE); let b = B(TAPE);
  let lp = lpos(i);
  let disp = -a.y * cos(TAU * (a.w + lp / a.z)) - b.x * cos(TAU * (b.z + lp / b.y));
  let nf = f32(P.N);
  var r = f32(i) + disp; r = r - nf * floor(r / nf);
  dst[i] = SF(f32(src[min(u32(r + 0.5), P.N - 1u) % P.N]));   // nearest sample: blending neighbours in U-Law is noise
}

// ---- TIME + BUFFER -----------------------------------------------------------------------
// Audacity echo is y[i] = x[i] + decay * y[i - D]; unrolled into a sum so every sample is independent.
@compute @workgroup_size(256) fn echo(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(ECHO); let D = i32(a.y); let decay = a.z; let K = u32(a.w);
  var acc = 0.0; var gk = 1.0; var j = i32(i);
  for (var k = 0u; k < K; k++) {
    if (j >= 0) { acc += gk * f32(src[u32(j)]); }
    else if (P.drift == 1u && j + i32(P.N) >= 0) { acc += gk * f32(echoPrev[u32(j + i32(P.N))]); }
    else { break; }
    j -= D; gk *= decay;
  }
  dst[i] = SF(acc * (1.0 - 0.7 * decay));
}

@compute @workgroup_size(256) fn reverb(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(REVERB); let n = u32(a.y);
  var acc = 0.0;
  for (var k = 0u; k < n; k++) {
    let d = i32(bitcast<f32>(lut[LUT_TAPS + 2u * k]));
    acc += bitcast<f32>(lut[LUT_TAPS + 2u * k + 1u]) * f32(src[wrapi(i32(i) - d, i32(P.N))]);
  }
  dst[i] = SF(f32(src[i]) * a.w + acc * a.z);
}

@compute @workgroup_size(256) fn stutter(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(STUTTER); let C = u32(a.y); let p = a.z;
  let k = i / C; var s = k; var n = 0u;
  loop {
    if (s == 0u || n >= 64u || rnd(21u, s) >= p) { break; }
    s -= 1u; n += 1u;
  }
  dst[i] = SF(f32(src[min(s * C + i % C, P.N - 1u)]));
}

@compute @workgroup_size(256) fn scatter(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(SCATTER); let G = u32(a.y); let p = a.z;
  let k = i / G;
  if (rnd(31u, k) < p) { dst[i] = SF(f32(src[(u32(rnd(32u, k) * f32(P.N - G)) + i % G) % P.N])); }
  else { dst[i] = SF(f32(src[i])); }
}

@compute @workgroup_size(256) fn reverse(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(REVERSE); let C = u32(a.y); let p = a.z;
  let k = i / C;
  // one store, with the index picked first: Adreno's compiler gets an if / else with a store in each
  // branch wrong here
  var j = i;
  if (rnd(41u, k) < p) { let s0 = k * C; let e = min(s0 + C, P.N); j = s0 + (e - 1u - i); }
  dst[i] = SF(f32(src[j]));
}

// samples above a threshold are sorted (ascending) back into the positions they came from
var<workgroup> key: array<f32, 256>;
var<workgroup> pre: array<u32, 256>;
@compute @workgroup_size(256) fn sort(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(SORT); let thr = a.y; let Bs = u32(a.z);
  let t = lid.x; let gi = wid.x * 256u + t;
  let inside = gi < P.N;
  var v = 0.0; if (inside) { v = f32(src[gi]); }
  let m = inside && v > thr;
  key[t] = select(1e9, v, m);
  pre[t] = select(0u, 1u, m);
  workgroupBarrier();
  for (var off = 1u; off < Bs; off = off << 1u) {
    var add = 0u;
    if ((t % Bs) >= off) { add = pre[t - off]; }
    workgroupBarrier();
    pre[t] += add;
    workgroupBarrier();
  }
  for (var k = 2u; k <= Bs; k = k << 1u) {
    for (var j = k >> 1u; j > 0u; j = j >> 1u) {
      let ixj = t ^ j;
      if (ixj > t) {
        let up = k == Bs || (t & k) == 0u;
        let x = key[t]; let y = key[ixj];
        if ((x > y) == up) { key[t] = y; key[ixj] = x; }
      }
      workgroupBarrier();
    }
  }
  if (inside) { if (m) { dst[gi] = SF(key[(t / Bs) * Bs + pre[t] - 1u]); } else { dst[gi] = SF(v); } }
}

// ---- FFT ---------------------------------------------------------------------------------
// 512-point blocks every 256 samples, sqrt-Hann windows in and out (they overlap-add to 1).
var<workgroup> fr: array<f32, 512>;
var<workgroup> fim: array<f32, 512>;
var<workgroup> gr: array<f32, 512>;
var<workgroup> gim: array<f32, 512>;
var<workgroup> mg: array<f32, 512>;
var<workgroup> phs: array<f32, 512>;
// cos and sin of TAU * j / 512 for j = 0..255, worked out once per block (each thread fills its own entry).
// Every butterfly of both transforms reads its rotation here, and both windows come from the same cosine,
// instead of calling cos and sin again: that was most of this pass's time on phone GPUs.
var<workgroup> twc: array<f32, 256>;
var<workgroup> tws: array<f32, 256>;

@compute @workgroup_size(256) fn spec_block(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let b = wid.x; let t = lid.x; let s0 = b * 256u;
  let voc = A(VOCODE).x > 0.0;
  let c0 = cos(TAU * f32(t) / 512.0);
  twc[t] = c0; tws[t] = sin(TAU * f32(t) / 512.0);
  // the sqrt-Hann window, sqrt(0.5 - 0.5 cos(TAU n / 512)), at n = t and at n = t + 256 (where the cosine
  // has the opposite sign)
  var wn = array<f32, 2>(sqrt(0.5 - 0.5 * c0), sqrt(0.5 + 0.5 * c0));
  for (var q = 0u; q < 2u; q++) {
    let n = t + q * 256u;
    let idx = (s0 + n) % P.N;
    let r = reverseBits(n) >> 23u;
    fr[r] = f32(src[idx]) * wn[q]; fim[r] = 0.0;
    if (voc) { gr[r] = f32(src2[idx]) * wn[q]; gim[r] = 0.0; }
  }
  workgroupBarrier();
  for (var s = 1u; s <= 9u; s++) {
    let m = 1u << s; let half = m >> 1u;
    let i1 = (t / half) * m + t % half; let i2 = i1 + half;
    // the rotation by -TAU (t % half) / m, read from the table: (t % half) / m = j / 512
    let j = (t % half) << (9u - s);
    let wr = twc[j]; let wi = -tws[j];
    let xr = fr[i2] * wr - fim[i2] * wi; let xi = fr[i2] * wi + fim[i2] * wr;
    fr[i2] = fr[i1] - xr; fim[i2] = fim[i1] - xi; fr[i1] += xr; fim[i1] += xi;
    if (voc) {
      let yr = gr[i2] * wr - gim[i2] * wi; let yi = gr[i2] * wi + gim[i2] * wr;
      gr[i2] = gr[i1] - yr; gim[i2] = gim[i1] - yi; gr[i1] += yr; gim[i1] += yi;
    }
    workgroupBarrier();
  }
  // Bins 0..256 carry everything (the signal is real), so only they are worked on from here to the rebuild:
  // this thread's bin t, and bin 256 as well on thread 0.
  let nq = select(1u, 2u, t == 0u);
  // 1) the 2nd source's magnitudes, smoothed across bins
  let va = A(VOCODE);
  if (voc) {
    for (var q = 0u; q < nq; q++) { let k = t + q * 256u; mg[k] = length(vec2f(gr[k], gim[k])); }
  }
  workgroupBarrier();
  var m2 = array<f32, 2>(0.0, 0.0);
  if (voc) {
    let w = i32(round(va.y * 8.0));
    for (var q = 0u; q < nq; q++) {
      let k = i32(t + q * 256u); var acc = 0.0; var n = 0.0;
      for (var d = -w; d <= w; d++) { let kk = k + d; if (kk >= 0 && kk <= 256) { acc += mg[kk]; n += 1.0; } }
      m2[q] = acc / max(n, 1.0);
    }
  }
  workgroupBarrier();
  // 2) this block's magnitude and phase, with VOCODE
  for (var q = 0u; q < nq; q++) {
    let k = t + q * 256u;
    var mag = length(vec2f(fr[k], fim[k]));
    if (voc) { mag = mix(mag, m2[q], va.x); }
    mg[k] = mag; phs[k] = atan2(fim[k], fr[k]);
  }
  workgroupBarrier();
  // 3) BLUR SPECTRUM
  let bl = A(FBLUR);
  var mb = array<f32, 2>(mg[t], 0.0);
  if (t == 0u) { mb[1] = mg[256u]; }
  if (bl.x > 0.0) {
    let w = i32(bl.y);
    for (var q = 0u; q < nq; q++) {
      let k = i32(t + q * 256u); var acc = 0.0; var n = 0.0;
      for (var d = -w; d <= w; d++) { let kk = k + d; if (kk >= 0 && kk <= 256) { acc += mg[kk]; n += 1.0; } }
      mb[q] = mix(mg[k], acc / max(n, 1.0), bl.x);
    }
  }
  workgroupBarrier();
  // 4) FREEZE SPECTRUM: blend toward the remembered spectrum, and remember the result
  let fz = A(FFREEZE);
  for (var q = 0u; q < nq; q++) {
    let k = t + q * 256u;
    let mi = (b * 512u + k) * 2u;
    var mag = mb[q]; var p = phs[k];
    if (fz.x > 0.0) {
      mag = mix(mag, specMem[mi], fz.x);
      if (fz.y * fz.x > 0.5) { p = specMem[mi + 1u]; }
    }
    specMem[mi] = mag; specMem[mi + 1u] = p;
    mg[k] = mag; phs[k] = p;
  }
  workgroupBarrier();
  // 5) SHIFT FREQUENCIES, ZERO PHASES, rebuild the full spectrum bit-reversed into gr/gim for the inverse
  let fs = A(FSHIFT);
  let bshift = select(0, i32(fs.y), fs.x > 0.0);
  let pz = A(FPHASE);
  for (var q = 0u; q < 2u; q++) {
    let k = t + q * 256u;
    if (k > 256u) { continue; }
    var mag = 0.0; var p = 0.0;
    let sb = i32(k) - bshift;
    if (sb >= 0 && sb <= 256) { mag = mg[sb]; p = phs[sb]; }
    if (pz.x > 0.0) {
      let goal = select(0.0, (rnds(91u, b, k) * 2.0 - 1.0) * PI, pz.y > 0.5);
      p = mix(p, goal, pz.x);
    }
    let re = mag * cos(p); var im = mag * sin(p);
    if (k == 0u || k == 256u) { im = 0.0; }
    let r = reverseBits(k) >> 23u;
    gr[r] = re; gim[r] = im;
    if (k > 0u && k < 256u) { let r2 = reverseBits(512u - k) >> 23u; gr[r2] = re; gim[r2] = -im; }
  }
  workgroupBarrier();
  for (var s = 1u; s <= 9u; s++) {
    let m = 1u << s; let half = m >> 1u;
    let i1 = (t / half) * m + t % half; let i2 = i1 + half;
    let j = (t % half) << (9u - s);
    let wr = twc[j]; let wi = tws[j];
    let xr = gr[i2] * wr - gim[i2] * wi; let xi = gr[i2] * wi + gim[i2] * wr;
    gr[i2] = gr[i1] - xr; gim[i2] = gim[i1] - xi; gr[i1] += xr; gim[i1] += xi;
    workgroupBarrier();
  }
  for (var q = 0u; q < 2u; q++) {
    let n = t + q * 256u;
    fftT[b * 512u + n] = gr[n] / 512.0 * wn[q];
  }
}

@compute @workgroup_size(256) fn spec_combine(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let b1 = i / 256u; let n = i % 256u;
  let b0 = (b1 + P.nspec - 1u) % P.nspec;
  dst[i] = SF(fftT[b1 * 512u + n] + fftT[b0 * 512u + n + 256u]);
}

// ---- BETWEEN FRAMES -----------------------------------------------------------------------
@compute @workgroup_size(256) fn melt(@builtin(global_invocation_id) g: vec3u) {
  let i = g.x; if (i >= P.N) { return; }
  let a = A(MELT); let thr = a.y; let drip = u32(a.z);
  let v = f32(src[i]);
  if (P.meltOk == 1u) {
    let old = f32(meltMem[(i + P.N - drip) % P.N]);
    if (abs(v - old) < thr) { dst[i] = SF(old); return; }
  }
  dst[i] = SF(v);
}

// ---- writing bytes --------------------------------------------------------------------------
@compute @workgroup_size(256) fn encode(@builtin(global_invocation_id) g: vec3u) {
  let k = g.x; if (k >= P.NB) { return; }
  let s = k / P.SB; let part = k % P.SB;
  let i = (s % P.C) * P.np + s / P.C;
  var b = 0u;
  if (i < P.N) {
    var v = f32(src[i]);
    if (!(v == v)) { v = 0.0; }
    let q = i32(clamp(v, -1.0, 0.99997) * 32768.0);
    if (P.SB == 1u) { b = lut[LUT_ENC + u32(q + 32768)]; }
    else {
      let u = u32(q) & 0xffffu; let hi = u >> 8u; let lo = u & 255u;
      b = select(select(hi, lo, part == 0u), select(lo, hi, part == 0u), P.beOut == 1u);
    }
  }
  let fk = f32(k);
  if (A(XOR).x > 0.0 && band(XOR, fk)) { b = b ^ u32(B(XOR).x); }
  if (A(ROTBITS).x > 0.0 && band(ROTBITS, fk)) { let r = u32(B(ROTBITS).x); b = ((b << r) | (b >> (8u - r))) & 255u; }
  let rp = A(REPLACE);
  if (rp.x > 0.0 && abs(i32(b) - i32(rp.y)) <= i32(rp.w)) { b = u32(rp.z); }
  b = b & 255u;
  if (A(SWAPNIB).x > 0.0 && band(SWAPNIB, fk)) { b = ((b << 4u) | (b >> 4u)) & 255u; }
  if (A(GRAYCODE).x > 0.0 && band(GRAYCODE, fk)) { b = b ^ (b >> 1u); }
  let sb = A(SHIFTBITS);
  if (sb.x > 0.0) { let n = u32(sb.y); b = select((b << n) & 255u, b >> n, sb.z > 0.5); }
  if (A(XORCOUNT).x > 0.0 && band(XORCOUNT, fk)) { b = b ^ (u32(fk * B(XORCOUNT).x) & 255u); }
  // dithers: cut the byte to 2^bits levels with a threshold from a pattern or noise
  let bp = select(3u, 2u, P.yuv == 1u);
  let ba = A(BAYER);
  if (ba.x > 0.0) {
    let p = k / bp; let lv = f32((1u << u32(ba.y)) - 1u);
    b = u32(clamp(floor(f32(b) / 255.0 * lv + bayer(p % P.W, p / P.W, u32(ba.z))) / lv * 255.0, 0.0, 255.0));
  }
  let rd = A(RANDDITHER);
  if (rd.x > 0.0) {
    let lv = f32((1u << u32(rd.y)) - 1u);
    let th = 0.5 + (rnd(97u, k) - 0.5) * rd.z * 2.0;
    b = u32(clamp(floor(f32(b) / 255.0 * lv + th) / lv * 255.0, 0.0, 255.0));
  }
  bdst[k] = b;
}

// Bayer threshold for a 2^n x 2^n matrix, in 0..1
fn bayer(x: u32, y: u32, n: u32) -> f32 {
  var v = 0u;
  for (var i = 0u; i < n; i++) {
    let xi = (x >> i) & 1u; let yi = (y >> i) & 1u;
    v = (v << 2u) | ((xi ^ yi) << 1u) | yi;
  }
  return (f32(v) + 0.5) / f32(1u << (2u * n));
}

// adding to every byte with the carry running on, as if the frame were one long number
@compute @workgroup_size(256) fn carry(@builtin(global_invocation_id) g: vec3u) {
  let k = g.x; if (k >= P.NB) { return; }
  let v = bsrc[k];
  if (!band(CARRY, f32(k))) { bdst[k] = v; return; }
  let add = u32(B(CARRY).x);
  var c = 0u; var j = k; var n = 0u;
  loop {
    if (j == 0u || n >= 32u) { break; }
    j -= 1u; n += 1u;
    let s = bsrc[j] + add;
    if (s > 255u) { c = 1u; break; }
    if (s < 255u) { break; }
  }
  bdst[k] = (v + add + c) & 255u;
}

// ---- inserts / deletes / WordPad: every byte works out where it lands (prefix sum), then moves there
// x = byte kept, y = junk bytes inserted before it, z = 0D inserted before it, w = byte written twice
fn edit(j: u32) -> vec4u {
  var kept = 1u; var ins = 0u; var wp = 0u; var dup = 0u;
  let ia = A(INSERT);
  if (ia.x > 0.0 && rnds(61u, u32(ia.w), j) < ia.y) { ins = u32(ia.z); }
  let da = A(DELETE);
  if (da.x > 0.0) {
    let n = u32(da.z);
    for (var q = 0u; q < n; q++) {
      if (q > j) { break; }
      if (rnds(71u, u32(da.w), j - q) < da.y) { kept = 0u; break; }
    }
  }
  let wa = A(WORDPAD);
  if (wa.x > 0.0 && bsrc[j] == u32(wa.y) && rnds(81u, 0u, j) < wa.z) { wp = 1u; }
  let dn = A(DROPNTH);
  if (dn.x > 0.0 && j % u32(dn.y) == 0u && rnds(83u, 0u, j / u32(dn.y)) < dn.z) { kept = 0u; }
  let dd = A(DUPNTH);
  if (dd.x > 0.0 && kept == 1u && j % u32(dd.y) == 0u && rnds(85u, 0u, j / u32(dd.y)) < dd.z) { dup = 1u; }
  return vec4u(kept, ins, wp, dup);
}

var<workgroup> scansh: array<u32, 256>;
@compute @workgroup_size(256) fn edit_scan1(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let t = lid.x; let base = wid.x * 1024u + t * 4u;
  var w = array<u32, 4>(0u, 0u, 0u, 0u); var tot = 0u;
  for (var q = 0u; q < 4u; q++) {
    let j = base + q;
    if (j < P.NB) { let e = edit(j); w[q] = e.x + e.y + e.z + e.w; tot += w[q]; }
  }
  scansh[t] = tot;
  workgroupBarrier();
  for (var off = 1u; off < 256u; off = off << 1u) {
    var add = 0u; if (t >= off) { add = scansh[t - off]; }
    workgroupBarrier(); scansh[t] += add; workgroupBarrier();
  }
  var run = scansh[t] - tot;
  for (var q = 0u; q < 4u; q++) { let j = base + q; if (j < P.NB) { scanW[j] = run; } run += w[q]; }
  if (t == 255u) { scanB[wid.x] = scansh[255]; }
}

@compute @workgroup_size(256) fn edit_scan2(@builtin(local_invocation_id) lid: vec3u) {
  let t = lid.x; let per = (P.nblk + 255u) / 256u; let s0 = t * per;
  var tot = 0u;
  for (var q = 0u; q < per; q++) { if (s0 + q < P.nblk) { tot += scanB[s0 + q]; } }
  scansh[t] = tot;
  workgroupBarrier();
  for (var off = 1u; off < 256u; off = off << 1u) {
    var add = 0u; if (t >= off) { add = scansh[t - off]; }
    workgroupBarrier(); scansh[t] += add; workgroupBarrier();
  }
  var run = scansh[t] - tot;
  for (var q = 0u; q < per; q++) { let x = s0 + q; if (x < P.nblk) { let v = scanB[x]; scanB[x] = run; run += v; } }
}

@compute @workgroup_size(256) fn edit_scatter(@builtin(global_invocation_id) g: vec3u) {
  let j = g.x; if (j >= P.NB) { return; }
  let e = edit(j);
  var pos = scanW[j] + scanB[j / 1024u];
  for (var q = 0u; q < e.y; q++) {
    if (pos < P.NB) { bdst[pos] = u32(rnds(92u, u32(A(INSERT).w), j * 64u + q) * 256.0) & 255u; }
    pos += 1u;
  }
  if (e.z == 1u) { if (pos < P.NB) { bdst[pos] = 13u; } pos += 1u; }
  if (e.w == 1u) { if (pos < P.NB) { bdst[pos] = bsrc[j]; } pos += 1u; }
  if (e.x == 1u && pos < P.NB) { bdst[pos] = bsrc[j]; }
}

// ---- RAM NOT REFRESHED: a frame store with failing writes and decaying bits ------------------
// dramMem holds each byte (bits 0-7) and the frames since it was last written (bits 8-23).
@compute @workgroup_size(256) fn dram(@builtin(global_invocation_id) g: vec3u) {
  let k = g.x; if (k >= P.NB) { return; }
  let a = A(DRAM); let R = a.y; let first = a.z > 0.5; let seed = u32(a.w);
  let m = dramMem[k];
  var v = m & 255u; var age = (m >> 8u) & 0xffffu;
  let bp = select(3u, 2u, P.yuv == 1u);
  let row = (k / bp) / P.W;
  if (first || rnds(111u, seed, row) >= a.x) { v = bsrc[k]; age = 0u; }     // this row's write went through
  else { age = min(age + 1u, 65535u); }
  if (age > 0u) {
    let ground = select(0u, 255u, ((row / 64u) & 1u) == 1u);   // cells decay to 0 or 1 by block
    for (var b = 0u; b < 8u; b++) {
      let u1 = max(rnds(113u, b, k), 1e-6); let u2 = rnds(117u, b, k);
      let t = R * exp(0.8 * sqrt(-2.0 * log(u1)) * cos(TAU * u2));   // each bit's own (log-normal) retention
      if (f32(age) > t) { v = (v & ~(1u << b)) | (ground & (1u << b)); }
    }
  }
  dramMem[k] = v | (age << 8u);
  bdst[k] = v;
}

// ---- bytes -> pixels ----------------------------------------------------------------------
fn yuv2rgb(Y: f32, U: f32, V: f32) -> u32 {
  let y = (Y - 16.0) * 1.164; let u = U - 128.0; let v = V - 128.0;
  let r = u32(clamp(y + 1.793 * v, 0.0, 255.0));
  let g = u32(clamp(y - 0.213 * u - 0.533 * v, 0.0, 255.0));
  let b = u32(clamp(y + 2.112 * u, 0.0, 255.0));
  return r | (g << 8u) | (b << 16u) | 0xff000000u;
}

fn bb(k: u32) -> u32 { return bsrc[k % P.NB]; }
fn rgb(r: u32, g: u32, b: u32) -> u32 { return (r & 255u) | ((g & 255u) << 8u) | ((b & 255u) << 16u) | 0xff000000u; }
fn frgb(c: vec3f) -> u32 { let v = vec3u(clamp(c, vec3f(0.0), vec3f(1.0)) * 255.0); return rgb(v.x, v.y, v.z); }

fn hue(h: f32) -> vec3f { return clamp(abs(fract(h + vec3f(0.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0) - 1.0, vec3f(0.0), vec3f(1.0)); }

fn palette(i: u32, which: u32, off: u32) -> u32 {
  if (which == 0u) { return frgb(hue(f32(i) / 256.0)); }
  if (which == 1u) {                       // VGA-style: 6x6x6 colour cube, then a grey ramp
    if (i < 216u) { return rgb((i / 36u) * 51u, ((i / 6u) % 6u) * 51u, (i % 6u) * 51u); }
    let gy = (i - 216u) * 6u; return rgb(gy, gy, gy);
  }
  if (which == 2u) {                       // thermal: black, red, yellow, white
    let t = f32(i) / 255.0;
    return frgb(vec3f(t * 3.0, t * 3.0 - 1.0, t * 3.0 - 2.0));
  }
  return frgb(hue(f32((i + off) % 256u) / 256.0));   // cycling
}

// the bytes of pixel p read as another pixel format
fn wrongfmt(p: u32, f: u32) -> u32 {
  if (f == 0u) { return rgb(bb(4u * p), bb(4u * p + 1u), bb(4u * p + 2u)); }                 // RGBA (4 bytes/px)
  if (f == 1u) { return rgb(bb(3u * p + 2u), bb(3u * p + 1u), bb(3u * p)); }                 // BGR
  if (f == 2u) {                                                                         // RGB565 (2 bytes/px)
    let v = bb(2u * p) | (bb(2u * p + 1u) << 8u);
    return rgb(((v >> 11u) & 31u) << 3u, ((v >> 5u) & 63u) << 2u, (v & 31u) << 3u);
  }
  if (f == 3u) { let y = bb(p); return rgb(y, y, y); }                                    // GRAY8 (1 byte/px)
  if (f == 4u) { let v = bb(p); return rgb((v >> 5u) << 5u, ((v >> 2u) & 7u) << 5u, (v & 3u) << 6u); }  // RGB332
  return yuv2rgb(f32(bb(3u * p)), f32(bb(3u * p + 1u)), f32(bb(3u * p + 2u)));            // YUV 4:4:4
}

// the pixel the display actually fetches for output pixel p (interlace, missed hsync, line buffer)
fn fetchPixel(p: u32) -> u32 {
  var x = p % P.W; var y = p / P.W;
  let fl = A(FIELDS);
  if (fl.x > 0.0 && (1.0 + cos(TAU * (fl.w + f32(y) / fl.z))) * 0.5 < fl.x) {
    let mode = u32(fl.y);
    if (mode == 0u) { y = y ^ 1u; }
    else if (mode == 1u) { y = y & ~1u; }
    else if (mode == 2u) { y = y | 1u; }
    else { y = y + 1u; }
    y = min(y, P.H - 1u);
  }
  let lb = A(LINEBUF);
  if (lb.x > 0.0 && (1.0 + cos(TAU * (B(LINEBUF).y + f32(y) / B(LINEBUF).x))) * 0.5 < lb.x) {
    let Lb = u32(lb.y); let pmax = min(x + u32(lb.z), P.W - 1u);
    x = pmax - (pmax - x % Lb) % Lb;                           // the last write that landed in slot x % Lb
  }
  var q = y * P.W + x;
  if (A(HSYNC).x > 0.0) { q += lut[LUT_ROWS + y]; }
  return q;                                                  // >= W*H: past the end of the frame (black)
}

fn pixelBytes(p: u32) -> u32 {
  if (p >= P.W * P.H) { return 0xff000000u; }
  var c: u32;
  if (P.yuv == 1u) {
    let q = (p / 2u) * 4u;
    c = yuv2rgb(f32(bsrc[2u * p]), f32(bsrc[q + 1u]), f32(bsrc[q + 3u]));
  } else {
    c = bsrc[3u * p] | (bsrc[3u * p + 1u] << 8u) | (bsrc[3u * p + 2u] << 16u) | 0xff000000u;
  }
  let wf = A(PIXFMT);
  if (wf.x > 0.0) {
    let row = f32(p / P.W);
    if ((1.0 + cos(TAU * (wf.w + row / wf.z))) * 0.5 < wf.x) { c = wrongfmt(p, u32(wf.y)); }
  }
  let pl = A(PALETTE);
  if (pl.x > 0.0) {
    let pc = palette(c & 255u, u32(pl.y), u32(pl.z));
    let a = unpack4x8unorm(c).rgb; let b2 = unpack4x8unorm(pc).rgb;
    c = frgb(mix(a, b2, pl.x));
  }
  return c;
}

fn color(p: u32) -> u32 { return pixelBytes(fetchPixel(p)); }

// HDMI TMDS: 8-bit byte -> 10-bit symbol and back (running disparity approximated per byte)
fn tmdsEnc(d: u32) -> u32 {
  let n1 = countOneBits(d);
  let xnor = n1 > 4u || (n1 == 4u && (d & 1u) == 0u);
  var q = d & 1u;
  for (var i = 1u; i < 8u; i++) {
    let x = ((q >> (i - 1u)) ^ (d >> i)) & 1u;
    q = q | (select(x, 1u - x, xnor) << i);
  }
  if (!xnor) { q = q | 256u; }
  if (countOneBits(q & 255u) > 4u) { q = (q & 256u) | (~q & 255u) | 512u; }
  return q;
}
fn tmdsDec(q: u32) -> u32 {
  var d = q & 255u;
  if ((q & 512u) != 0u) { d = ~d & 255u; }
  var o = d & 1u;
  for (var i = 1u; i < 8u; i++) {
    let x = ((d >> i) ^ (d >> (i - 1u))) & 1u;
    o = o | (select(1u - x, x, (q & 256u) != 0u) << i);
  }
  return o;
}

@compute @workgroup_size(256) fn pack(@builtin(global_invocation_id) g: vec3u) {
  let p = g.x; if (p >= P.W * P.H) { return; }
  var c = color(p);
  let cp = A(COMPOSITE);
  if (cp.x > 0.0) {                     // encode one subcarrier cycle around x to composite, decode with phase error
    let T = u32(cp.y); let gain = cp.z; let perr = cp.x * PI;   // up to 180 degrees
    let x = p % P.W; let y = p / P.W; let rowph = f32(y & 1u) * PI;
    var ys = 0.0; var us = 0.0; var vs = 0.0;
    for (var i = 0u; i < T; i++) {
      let xi = u32(clamp(i32(x) + i32(i) - i32(T / 2u), 0, i32(P.W) - 1));
      let col = unpack4x8unorm(color(y * P.W + xi)).rgb;
      let Y = dot(col, vec3f(0.299, 0.587, 0.114)); let U = 0.492 * (col.b - Y); let V = 0.877 * (col.r - Y);
      let th = TAU * f32(xi) / f32(T) + rowph;
      let sig = Y + U * sin(th) + V * cos(th);
      ys += sig; us += sig * sin(th + perr); vs += sig * cos(th + perr);
    }
    let n = f32(T);
    let Yd = ys / n; let Ud = 2.0 * us / n * gain; let Vd = 2.0 * vs / n * gain;
    c = frgb(vec3f(Yd + 1.140 * Vd, Yd - 0.395 * Ud - 0.581 * Vd, Yd + 2.032 * Ud));
  }
  let te = A(TMDSERR);
  if (te.x > 0.0 && rnd(101u, p / u32(te.z)) < te.y) {
    for (var ch = 0u; ch < 3u; ch++) {          // link channel 0 = blue, 1 = green, 2 = red
      if (u32(te.w) == 3u || u32(te.w) == ch) {
        let sh = 8u * (2u - ch);
        let q = tmdsEnc((c >> sh) & 255u) ^ (1u << (pcg(p * 3u + ch + P.frame * 7u) % 10u));
        c = (c & ~(255u << sh)) | (tmdsDec(q) << sh);
      }
    }
  }
  let td = A(TMDSDROP);
  if (td.x > 0.0) {
    let L = u32(td.z); let blk = p / L;
    if (rnd(103u, blk) < td.y) {
      let hold = color(blk * L);                 // the last value the channel locked onto
      for (var ch = 0u; ch < 3u; ch++) {
        if (u32(td.w) == 3u || u32(td.w) == ch) {
          let sh = 8u * (2u - ch);
          c = (c & ~(255u << sh)) | (hold & (255u << sh));
        }
      }
    }
  }
  outpix[p] = c;
}

// YUV input shown as is (for the clean picture), written as RGBA into bdst
@compute @workgroup_size(256) fn pack_clean(@builtin(global_invocation_id) g: vec3u) {
  let p = g.x; if (p >= P.W * P.H) { return; }
  let q = (p / 2u) * 4u;
  bdst[p] = yuv2rgb(f32(inByte(2u * p)), f32(inByte(q + 1u)), f32(inByte(q + 3u)));
}

const TS: u32 = 32u;          // samples per tile row
const TP: u32 = 33u;          // padded row pitch (avoids bank conflicts)
var<workgroup> tile: array<f32, 2112>;

@compute @workgroup_size(64) fn smear(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(SMEAR); let b = B(SMEAR);
  let g = a.y; let k = a.z; let WU = u32(a.w); let high = b.x > 0.5; let wet = b.y; let dry = b.z;
  let a1 = 1.0 / (1.0 + g * (g + k)); let a2 = g * a1; let a3 = g * a2;
  var ic1 = 0.0; var ic2 = 0.0;
  let t = lid.x;
  let chunk0 = wid.x * 64u;
  let total = WU + P.CK;
  let myStart = (chunk0 + t) * P.CK;
  // positions step forward and wrap with a compare, not a division (integer division is slow on GPUs)
  var idx = (myStart + 2u * P.N - WU) % P.N;
  var ph20 = idx % 20u; var ph30 = idx % 30u;
  for (var s = 0u; s < total; s += TS) {
    for (var k = 0u; k < TS; k++) {
      let li = k * 64u + t; let c = li / TS; let off = li % TS;
      let start = (chunk0 + c) * P.CK;
      var v = 0.0;
      if (start < P.N) {
        var gi = start + 2u * P.N - WU + s + off;     // < 3N, so at most two subtractions
        if (gi >= P.N) { gi -= P.N; }
        if (gi >= P.N) { gi -= P.N; }
        v = f32(src[gi]);
      }
      tile[c * TP + off] = v;
    }
    workgroupBarrier();
    for (var off = 0u; off < TS; off++) {
      let j = s + off;
      let x = tile[t * TP + off];
      let v3 = x - ic2; let v1 = a1 * ic1 + a2 * v3; let v2 = ic2 + a2 * ic1 + a3 * v3;
      ic1 = 2.0 * v1 - ic1; ic2 = 2.0 * v2 - ic2;
      let y = select(v2, (x - k * v1 - v2) * wet + x * dry, high);
      tile[t * TP + off] = y;
      idx += 1u; if (idx == P.N) { idx = 0u; }
      ph20 += 1u; if (ph20 == 20u) { ph20 = 0u; }
      ph30 += 1u; if (ph30 == 30u) { ph30 = 0u; }
    }
    workgroupBarrier();
    if (s + TS > WU) {
      for (var k = 0u; k < TS; k++) {
        let li = k * 64u + t; let c = li / TS; let off = li % TS;
        let j = s + off;
        let start = (chunk0 + c) * P.CK;
        if (j >= WU && start + j - WU < P.N) { dst[start + j - WU] = SF(tile[c * TP + off]); }
      }
    }
    workgroupBarrier();
  }
}

@compute @workgroup_size(64) fn edge(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(EDGE); let b = B(EDGE);
  let g = a.y; let k = a.z; let WU = u32(a.w); let high = b.x > 0.5; let wet = b.y; let dry = b.z;
  let a1 = 1.0 / (1.0 + g * (g + k)); let a2 = g * a1; let a3 = g * a2;
  var ic1 = 0.0; var ic2 = 0.0;
  let t = lid.x;
  let chunk0 = wid.x * 64u;
  let total = WU + P.CK;
  let myStart = (chunk0 + t) * P.CK;
  // positions step forward and wrap with a compare, not a division (integer division is slow on GPUs)
  var idx = (myStart + 2u * P.N - WU) % P.N;
  var ph20 = idx % 20u; var ph30 = idx % 30u;
  for (var s = 0u; s < total; s += TS) {
    for (var k = 0u; k < TS; k++) {
      let li = k * 64u + t; let c = li / TS; let off = li % TS;
      let start = (chunk0 + c) * P.CK;
      var v = 0.0;
      if (start < P.N) {
        var gi = start + 2u * P.N - WU + s + off;     // < 3N, so at most two subtractions
        if (gi >= P.N) { gi -= P.N; }
        if (gi >= P.N) { gi -= P.N; }
        v = f32(src[gi]);
      }
      tile[c * TP + off] = v;
    }
    workgroupBarrier();
    for (var off = 0u; off < TS; off++) {
      let j = s + off;
      let x = tile[t * TP + off];
      let v3 = x - ic2; let v1 = a1 * ic1 + a2 * v3; let v2 = ic2 + a2 * ic1 + a3 * v3;
      ic1 = 2.0 * v1 - ic1; ic2 = 2.0 * v2 - ic2;
      let y = select(v2, (x - k * v1 - v2) * wet + x * dry, high);
      tile[t * TP + off] = y;
      idx += 1u; if (idx == P.N) { idx = 0u; }
      ph20 += 1u; if (ph20 == 20u) { ph20 = 0u; }
      ph30 += 1u; if (ph30 == 30u) { ph30 = 0u; }
    }
    workgroupBarrier();
    if (s + TS > WU) {
      for (var k = 0u; k < TS; k++) {
        let li = k * 64u + t; let c = li / TS; let off = li % TS;
        let j = s + off;
        let start = (chunk0 + c) * P.CK;
        if (j >= WU && start + j - WU < P.N) { dst[start + j - WU] = SF(tile[c * TP + off]); }
      }
    }
    workgroupBarrier();
  }
}

@compute @workgroup_size(64) fn phaser(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(PHASER); let b = B(PHASER);
  let amt = a.x; let depth = a.y; let fb = a.z; let period = a.w; let ph0 = b.x; let WU = u32(b.y);
  let norm = exp(4.0) - 1.0;
  var o0 = 0.0; var o1 = 0.0; var o2 = 0.0; var o3 = 0.0; var fbout = 0.0; var gain = 0.0;
  let t = lid.x;
  let chunk0 = wid.x * 64u;
  let total = WU + P.CK;
  let myStart = (chunk0 + t) * P.CK;
  // positions step forward and wrap with a compare, not a division (integer division is slow on GPUs)
  var idx = (myStart + 2u * P.N - WU) % P.N;
  var ph20 = idx % 20u; var ph30 = idx % 30u;
  for (var s = 0u; s < total; s += TS) {
    for (var k = 0u; k < TS; k++) {
      let li = k * 64u + t; let c = li / TS; let off = li % TS;
      let start = (chunk0 + c) * P.CK;
      var v = 0.0;
      if (start < P.N) {
        var gi = start + 2u * P.N - WU + s + off;     // < 3N, so at most two subtractions
        if (gi >= P.N) { gi -= P.N; }
        if (gi >= P.N) { gi -= P.N; }
        v = f32(src[gi]);
      }
      tile[c * TP + off] = v;
    }
    workgroupBarrier();
    for (var off = 0u; off < TS; off++) {
      let j = s + off;
      let x = tile[t * TP + off];
      if (j == 0u || ph20 == 0u) {
        let q = idx - ph20;
        let shp = (1.0 + cos(TAU * (ph0 + lpos(q) / period))) * 0.5;
        gain = 1.0 - (exp(shp * 4.0) - 1.0) / norm / 255.0 * depth;
      }
      var m = x + fbout * fb;
      var tmp = o0; o0 = gain * tmp + m; m = tmp - gain * o0;
      tmp = o1; o1 = gain * tmp + m; m = tmp - gain * o1;
      tmp = o2; o2 = gain * tmp + m; m = tmp - gain * o2;
      tmp = o3; o3 = gain * tmp + m; m = tmp - gain * o3;
      fbout = clamp(m, -8.0, 8.0);
      let y = mix(x, (m + x) * 0.75, amt);
      tile[t * TP + off] = y;
      idx += 1u; if (idx == P.N) { idx = 0u; }
      ph20 += 1u; if (ph20 == 20u) { ph20 = 0u; }
      ph30 += 1u; if (ph30 == 30u) { ph30 = 0u; }
    }
    workgroupBarrier();
    if (s + TS > WU) {
      for (var k = 0u; k < TS; k++) {
        let li = k * 64u + t; let c = li / TS; let off = li % TS;
        let j = s + off;
        let start = (chunk0 + c) * P.CK;
        if (j >= WU && start + j - WU < P.N) { dst[start + j - WU] = SF(tile[c * TP + off]); }
      }
    }
    workgroupBarrier();
  }
}

@compute @workgroup_size(64) fn wah(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(WAH); let b = B(WAH);
  let amt = a.x; let depth = a.y; let res = a.z; let period = a.w; let ph0 = b.x; let WU = u32(b.y);
  let ofs = 0.25;
  var x1 = 0.0; var x2 = 0.0; var y1 = 0.0; var y2 = 0.0;
  var b0 = 0.0; var b1 = 0.0; var a1 = 0.0; var a2 = 0.0; var inv = 1.0;
  let t = lid.x;
  let chunk0 = wid.x * 64u;
  let total = WU + P.CK;
  let myStart = (chunk0 + t) * P.CK;
  // positions step forward and wrap with a compare, not a division (integer division is slow on GPUs)
  var idx = (myStart + 2u * P.N - WU) % P.N;
  var ph20 = idx % 20u; var ph30 = idx % 30u;
  for (var s = 0u; s < total; s += TS) {
    for (var k = 0u; k < TS; k++) {
      let li = k * 64u + t; let c = li / TS; let off = li % TS;
      let start = (chunk0 + c) * P.CK;
      var v = 0.0;
      if (start < P.N) {
        var gi = start + 2u * P.N - WU + s + off;     // < 3N, so at most two subtractions
        if (gi >= P.N) { gi -= P.N; }
        if (gi >= P.N) { gi -= P.N; }
        v = f32(src[gi]);
      }
      tile[c * TP + off] = v;
    }
    workgroupBarrier();
    for (var off = 0u; off < TS; off++) {
      let j = s + off;
      let x = tile[t * TP + off];
      if (j == 0u || ph30 == 0u) {
        let q = idx - ph30;
        var f = (1.0 + cos(TAU * (ph0 + lpos(q) / period))) * 0.5;
        f = exp((f * depth * (1.0 - ofs) + ofs - 1.0) * 6.0);
        let om = PI * f * 0.98; let sn = sin(om); let cs = cos(om); let al = sn / (2.0 * res);
        b0 = (1.0 - cs) * 0.5; b1 = 1.0 - cs; a1 = -2.0 * cs; a2 = 1.0 - al; inv = 1.0 / (1.0 + al);
      }
      let w = clamp((b0 * x + b1 * x1 + b0 * x2 - a1 * y1 - a2 * y2) * inv, -16.0, 16.0);
      x2 = x1; x1 = x; y2 = y1; y1 = w;
      let y = mix(x, w * 0.85, amt);
      tile[t * TP + off] = y;
      idx += 1u; if (idx == P.N) { idx = 0u; }
      ph20 += 1u; if (ph20 == 20u) { ph20 = 0u; }
      ph30 += 1u; if (ph30 == 30u) { ph30 = 0u; }
    }
    workgroupBarrier();
    if (s + TS > WU) {
      for (var k = 0u; k < TS; k++) {
        let li = k * 64u + t; let c = li / TS; let off = li % TS;
        let j = s + off;
        let start = (chunk0 + c) * P.CK;
        if (j >= WU && start + j - WU < P.N) { dst[start + j - WU] = SF(tile[c * TP + off]); }
      }
    }
    workgroupBarrier();
  }
}

@compute @workgroup_size(64) fn diffuse(@builtin(workgroup_id) wid: vec3u, @builtin(local_invocation_id) lid: vec3u) {
  let a = A(DIFFUSE);
  let lv = a.y; let fb = a.z; let WU = u32(a.w);
  var err = 0.0;
  let t = lid.x;
  let chunk0 = wid.x * 64u;
  let total = WU + P.CK;
  let myStart = (chunk0 + t) * P.CK;
  // positions step forward and wrap with a compare, not a division (integer division is slow on GPUs)
  var idx = (myStart + 2u * P.N - WU) % P.N;
  var ph20 = idx % 20u; var ph30 = idx % 30u;
  for (var s = 0u; s < total; s += TS) {
    for (var k = 0u; k < TS; k++) {
      let li = k * 64u + t; let c = li / TS; let off = li % TS;
      let start = (chunk0 + c) * P.CK;
      var v = 0.0;
      if (start < P.N) {
        var gi = start + 2u * P.N - WU + s + off;     // < 3N, so at most two subtractions
        if (gi >= P.N) { gi -= P.N; }
        if (gi >= P.N) { gi -= P.N; }
        v = f32(src[gi]);
      }
      tile[c * TP + off] = v;
    }
    workgroupBarrier();
    for (var off = 0u; off < TS; off++) {
      let j = s + off;
      let x = tile[t * TP + off];
      let v = x + err * fb;
      let y = clamp(round(v * lv) / lv, -1.0, 1.0);
      err = clamp(v - y, -1.0, 1.0);
      tile[t * TP + off] = y;
      idx += 1u; if (idx == P.N) { idx = 0u; }
      ph20 += 1u; if (ph20 == 20u) { ph20 = 0u; }
      ph30 += 1u; if (ph30 == 30u) { ph30 = 0u; }
    }
    workgroupBarrier();
    if (s + TS > WU) {
      for (var k = 0u; k < TS; k++) {
        let li = k * 64u + t; let c = li / TS; let off = li % TS;
        let j = s + off;
        let start = (chunk0 + c) * P.CK;
        if (j >= WU && start + j - WU < P.N) { dst[start + j - WU] = SF(tile[c * TP + off]); }
      }
    }
    workgroupBarrier();
  }
}
