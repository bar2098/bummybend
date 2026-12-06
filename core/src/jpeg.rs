//! JPEG BYTE CORRUPTION, for real and the same on every platform: each frame is encoded to a baseline JPEG,
//! bytes inside its compressed image data are overwritten, and a decoder decodes whatever is left.
//!
//! The file written is an ordinary JPEG (standard Huffman tables, and the quantisation ffmpeg's MJPEG encoder
//! uses for `-q:v`). The decoder treats damaged data the way ffmpeg's MJPEG decoder does:
//!   - a damaged code usually still decodes to *something*, so the blocks after it come out shifted and with
//!     the wrong brightness and colour (each block's DC value is stored as a difference from the last one);
//!   - an impossible code, a run past the end of a block, or running out of data stops the scan there;
//!   - blocks never reached keep what the decoder's picture buffer already held: the previous frame.
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

/// The generator the damage is drawn from (xorshift).
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

/// Where the damage generator starts.
pub const SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// JPEG QUALITY knob -> quantiser scale: 2 (fine) .. 31 (coarse), ffmpeg's `-q:v`.
pub fn quality(jpeg_x: f64) -> i64 {
    2 + ((1.0 - jpeg_x) * 29.0).round_ties_even() as i64
}

/// Overwrite bytes of the compressed image data (everything after `scan_start`, up to the end-of-image marker).
/// Marker bytes and the stuffed byte after an FF are left alone, so the file keeps its structure.
pub fn corrupt(jpg: &mut [u8], scan_start: usize, amount: f64, rng: &mut Rng) {
    let end = jpg.len().saturating_sub(2);
    if amount <= 0.0 || scan_start == 0 || end < scan_start + 16 {
        return;
    }
    for _ in 0..1 + (amount * amount * 80.0).round_ties_even() as usize {
        let k = scan_start + rng.below(end - scan_start);
        if jpg[k - 1] == 0xFF || jpg[k] == 0xFF {
            continue;
        }
        jpg[k] = rng.below(255) as u8;
    }
}

// ---- tables ---------------------------------------------------------------------------------------------

/// zigzag position -> position in the 8x8 block
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// The MPEG default intra matrix: ffmpeg's MJPEG encoder scales it by the quantiser for every coefficient
/// but the first, which always gets 8.
const MPEG_INTRA: [u16; 64] = [
    8, 16, 19, 22, 26, 27, 29, 34, 16, 16, 22, 24, 27, 29, 34, 37, 19, 22, 26, 27, 29, 34, 34, 38, 22, 22, 26, 27, 29, 34, 37, 40,
    22, 26, 27, 29, 32, 35, 40, 48, 26, 27, 29, 32, 35, 40, 48, 58, 26, 27, 29, 34, 38, 46, 56, 69, 27, 29, 35, 38, 46, 56, 69, 83,
];

fn quant_table(qscale: i64) -> [i32; 64] {
    let q = qscale.clamp(1, 31) as i32;
    let mut t = [0i32; 64];
    for (i, v) in t.iter_mut().enumerate() {
        *v = ((MPEG_INTRA[i] as i32 * q) >> 3).clamp(1, 255);
    }
    t[0] = 8;
    t
}

// The standard Huffman tables (JPEG Annex K): how many codes of each length 1..16, then the symbols in code order.
const DC_LUM_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_CHR_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUM_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_LUM_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91,
    0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a,
    0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53,
    0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79,
    0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9,
    0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2,
    0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];
const AC_CHR_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_CHR_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14,
    0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17,
    0x18, 0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a,
    0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78,
    0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3,
    0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2,
    0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];

struct Huff {
    code: [u16; 256],
    len: [u8; 256],
    /// the next 16 bits of the stream -> (code length << 8) | symbol; 0 where no code matches
    lut: Vec<u16>,
}

fn huff(bits: &[u8; 16], vals: &[u8]) -> Huff {
    let mut h = Huff { code: [0; 256], len: [0; 256], lut: vec![0u16; 1 << 16] };
    let (mut code, mut k) = (0usize, 0usize);
    for l in 1..=16usize {
        for _ in 0..bits[l - 1] {
            let sym = vals[k] as usize;
            k += 1;
            h.code[sym] = code as u16;
            h.len[sym] = l as u8;
            let start = code << (16 - l);
            for e in &mut h.lut[start..start + (1 << (16 - l))] {
                *e = ((l as u16) << 8) | sym as u16;
            }
            code += 1;
        }
        code <<= 1;
    }
    h
}

// ---- the transform ------------------------------------------------------------------------------------------
// The Arai-Agui-Nakajima DCT. Its results are scaled by AAN[row] * AAN[column] * 8; the quantiser tables carry that.
const AAN: [f32; 8] = [1.0, 1.387_039_8, 1.306_563, 1.175_875_6, 1.0, 0.785_694_96, 0.541_196_1, 0.275_899_38];

#[inline]
fn fdct8(d: &mut [f32; 64], o: usize, s: usize) {
    let (t0, t7) = (d[o] + d[o + 7 * s], d[o] - d[o + 7 * s]);
    let (t1, t6) = (d[o + s] + d[o + 6 * s], d[o + s] - d[o + 6 * s]);
    let (t2, t5) = (d[o + 2 * s] + d[o + 5 * s], d[o + 2 * s] - d[o + 5 * s]);
    let (t3, t4) = (d[o + 3 * s] + d[o + 4 * s], d[o + 3 * s] - d[o + 4 * s]);
    let (t10, t13, t11, t12) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
    d[o] = t10 + t11;
    d[o + 4 * s] = t10 - t11;
    let z1 = (t12 + t13) * 0.707_106_77;
    d[o + 2 * s] = t13 + z1;
    d[o + 6 * s] = t13 - z1;
    let (t10, t11, t12) = (t4 + t5, t5 + t6, t6 + t7);
    let z5 = (t10 - t12) * 0.382_683_43;
    let z2 = 0.541_196_1 * t10 + z5;
    let z4 = 1.306_563 * t12 + z5;
    let z3 = t11 * 0.707_106_77;
    let (z11, z13) = (t7 + z3, t7 - z3);
    d[o + 5 * s] = z13 + z2;
    d[o + 3 * s] = z13 - z2;
    d[o + s] = z11 + z4;
    d[o + 7 * s] = z11 - z4;
}

fn fdct(d: &mut [f32; 64]) {
    for r in 0..8 {
        fdct8(d, r * 8, 1);
    }
    for c in 0..8 {
        fdct8(d, c, 8);
    }
}

// The decoder's inverse transform has the same fixed-point arithmetic as ffmpeg's ("simple" IDCT), so a damaged
// file decodes to the same picture here as it does there. Cosines as 14-bit integers; rows are kept as 16-bit
// values with three extra bits. A DC value that damage has pushed far out of range does not fit in those 16
// bits and wraps around: runaway brightness flips to black and back instead of sticking at white.
const W1: i32 = 22725;
const W2: i32 = 21407;
const W3: i32 = 19266;
const W4: i32 = 16383;
const W5: i32 = 12873;
const W6: i32 = 8867;
const W7: i32 = 4520;
/// Factors of inputs 0, 2, 4, 6 and of inputs 1, 3, 5, 7 for outputs 0..3; output 7 - n is (even - odd).
const EVEN: [[i32; 4]; 4] = [[W4, W2, W4, W6], [W4, W6, -W4, -W2], [W4, -W6, -W4, W2], [W4, -W2, W4, -W6]];
const ODD: [[i32; 4]; 4] = [[W1, W3, W5, W7], [W3, -W7, -W1, -W5], [W5, -W1, W7, W3], [W7, -W5, W3, -W1]];

#[inline]
fn dot4(f: &[i32; 4], a: i32, b: i32, c: i32, d: i32) -> i32 {
    f[0].wrapping_mul(a).wrapping_add(f[1].wrapping_mul(b)).wrapping_add(f[2].wrapping_mul(c)).wrapping_add(f[3].wrapping_mul(d))
}

/// A block whose only value is its DC: every pixel is the same.
#[inline]
fn idct_flat(dc: i16) -> u8 {
    let row = ((dc as i32) << 3) as i16 as i32;
    (W4.wrapping_mul(row + 32) >> 20).clamp(0, 255) as u8
}

/// Dequantised block -> 8x8 pixels at `dst` (rows `stride` apart).
fn idct_put(b: &mut [i16; 64], dst: &mut [u8], stride: usize) {
    for row in b.chunks_exact_mut(8) {
        if row[1..].iter().all(|&v| v == 0) {
            row.fill(((row[0] as i32) << 3) as i16);
            continue;
        }
        let x: [i32; 8] = std::array::from_fn(|k| row[k] as i32);
        for n in 0..4 {
            let e = dot4(&EVEN[n], x[0], x[2], x[4], x[6]).wrapping_add(1 << 10);
            let o = dot4(&ODD[n], x[1], x[3], x[5], x[7]);
            row[n] = (e.wrapping_add(o) >> 11) as i16;
            row[7 - n] = (e.wrapping_sub(o) >> 11) as i16;
        }
    }
    for c in 0..8 {
        let x: [i32; 8] = std::array::from_fn(|k| b[k * 8 + c] as i32);
        for n in 0..4 {
            let e = dot4(&EVEN[n], x[0] + 32, x[2], x[4], x[6]);
            let o = dot4(&ODD[n], x[1], x[3], x[5], x[7]);
            dst[n * stride + c] = (e.wrapping_add(o) >> 20).clamp(0, 255) as u8;
            dst[(7 - n) * stride + c] = (e.wrapping_sub(o) >> 20).clamp(0, 255) as u8;
        }
    }
}

/// Round to the nearest whole number with a plain float-to-int conversion (fast on every CPU).
#[inline]
fn near(v: f32) -> i32 {
    (v + 16384.5) as i32 - 16384
}

// ---- bits ---------------------------------------------------------------------------------------------------

struct BitWriter {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}
impl BitWriter {
    #[inline]
    fn put(&mut self, code: u32, len: u32) {
        self.acc = (self.acc << len) | (code & ((1u32 << len) - 1));
        self.n += len;
        while self.n >= 8 {
            let b = (self.acc >> (self.n - 8)) as u8;
            self.out.push(b);
            if b == 0xFF {
                self.out.push(0); // a stuffed zero, so the byte isn't taken for a marker
            }
            self.n -= 8;
        }
        self.acc &= (1u32 << self.n) - 1;
    }
}

/// Reads the scan (stuffing already removed, zero bytes appended). Past the end it reads zeros, as ffmpeg's does.
struct BitReader<'a> {
    d: &'a [u8],
    pos: usize,
    end: usize,
}
impl BitReader<'_> {
    #[inline]
    fn peek(&self) -> u32 {
        let i = (self.pos >> 3).min(self.end);
        let v = ((self.d[i] as u32) << 16) | ((self.d[i + 1] as u32) << 8) | self.d[i + 2] as u32;
        (v >> (8 - (self.pos & 7) as u32)) & 0xFFFF
    }
    #[inline]
    fn bits(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek() >> (16 - n);
        self.pos += n as usize;
        v
    }
}

#[inline]
fn bit_length(v: i32) -> u32 {
    32 - v.unsigned_abs().leading_zeros()
}
/// The JPEG "extend" rule: n bits -> a signed value.
#[inline]
fn extend(v: u32, n: u32) -> i32 {
    if n == 0 {
        0
    } else if v >> (n - 1) != 0 {
        v as i32
    } else {
        v as i32 - (1 << n) + 1
    }
}

fn put_block(w: &mut BitWriter, z: &[i16], eob: usize, pred: &mut i32, dc: &Huff, ac: &Huff) {
    let d = z[0] as i32 - *pred;
    *pred = z[0] as i32;
    let s = bit_length(d);
    w.put(dc.code[s as usize] as u32, dc.len[s as usize] as u32);
    w.put((if d < 0 { d - 1 } else { d }) as u32, s);
    let mut run = 0usize;
    for &v in &z[1..=eob] {
        let v = v as i32;
        if v == 0 {
            run += 1;
            continue;
        }
        while run >= 16 {
            w.put(ac.code[0xF0] as u32, ac.len[0xF0] as u32);
            run -= 16;
        }
        let s = bit_length(v);
        let sym = (run << 4) | s as usize;
        w.put(ac.code[sym] as u32, ac.len[sym] as u32);
        w.put((if v < 0 { v - 1 } else { v }) as u32, s);
        run = 0;
    }
    if eob < 63 {
        w.put(ac.code[0] as u32, ac.len[0] as u32); // end of block
    }
}

/// One block, by ffmpeg's rules. `Ok(true)` if it has more than the DC value; `Err` stops the scan.
fn read_block(r: &mut BitReader, blk: &mut [i16], last_dc: &mut i32, dc: &Huff, ac: &Huff, qz: &[i32; 64]) -> Result<bool, ()> {
    let e = dc.lut[r.peek() as usize];
    if e == 0 {
        return Err(());
    }
    r.pos += (e >> 8) as usize;
    let s = (e & 0xFF) as u32;
    // the running DC value is never limited; only what goes into the block is
    let v = extend(r.bits(s), s).wrapping_mul(qz[0]).wrapping_add(*last_dc);
    *last_dc = v;
    blk[0] = v.clamp(-32768, 32767) as i16;
    let (mut i, mut has_ac) = (0usize, false);
    loop {
        let e = ac.lut[r.peek() as usize];
        if e == 0 {
            return Err(());
        }
        r.pos += (e >> 8) as usize;
        let sym = (e & 0xFF) as usize;
        if sym == 0 {
            break; // end of block
        }
        let size = (sym & 15) as u32;
        i += (sym >> 4) + 1;
        if size == 0 {
            if i >= 63 {
                break;
            }
            continue; // sixteen zeros
        }
        let level = extend(r.bits(size), size);
        if i > 63 {
            return Err(()); // a run past the end of the block
        }
        blk[ZIGZAG[i]] = (level * qz[i]) as i16;
        has_ac = true;
        if i >= 63 {
            break;
        }
    }
    Ok(has_ac)
}

/// Run `f` over the items, split across up to four threads.
pub(crate) fn par<T: Send>(items: &mut [T], f: impl Fn(&mut T) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
    if threads <= 1 || items.len() < 16 {
        items.iter_mut().for_each(f);
        return;
    }
    let per = items.len().div_ceil(threads);
    std::thread::scope(|s| {
        for chunk in items.chunks_mut(per) {
            let f = &f;
            s.spawn(move || chunk.iter_mut().for_each(f));
        }
    });
}

// ---- the codec ----------------------------------------------------------------------------------------------

/// Encoder and decoder for one frame size. RGBA frames are coded as 4:4:4 YCbCr; packed YUYV frames as 4:2:2,
/// stretched from video range to full range and back (what ffmpeg does for a JPEG).
pub struct Codec {
    w: usize,
    h: usize,
    yuv: bool,
    /// blocks per row of luma / of each chroma plane, rows of blocks
    bw0: usize,
    bw1: usize,
    bh: usize,
    tables: [Huff; 4], // DC luma, AC luma, DC chroma, AC chroma
    // encoder: quantised blocks in zigzag order and each block's last non-zero position, one row of blocks
    // after another (all luma blocks of the row, then Cb, then Cr)
    enc: Vec<i16>,
    eob: Vec<u8>,
    // decoder: the scan's bytes, dequantised blocks, what each block is (0 not reached, 1 flat, 2 full), and the
    // picture buffer, which keeps its contents from frame to frame (8 luma rows, 8 Cb rows, 8 Cr rows per row of blocks)
    scan: Vec<u8>,
    dec: Vec<i16>,
    kind: Vec<u8>,
    planes: Vec<u8>,
    // video range <-> full range
    to_full: [[u8; 256]; 2],
    to_video: [[u8; 256]; 2],
}

impl Codec {
    pub fn new(w: u32, h: u32, yuv: bool) -> Self {
        let (w, h) = (w as usize, h as usize);
        let bh = h.div_ceil(8);
        let (bw0, bw1) = if yuv { (2 * w.div_ceil(16), w.div_ceil(16)) } else { (w.div_ceil(8), w.div_ceil(8)) };
        let row_blocks = bw0 + 2 * bw1;
        let mut to_full = [[0u8; 256]; 2];
        let mut to_video = [[0u8; 256]; 2];
        for v in 0..256usize {
            let f = v as f32;
            to_full[0][v] = ((f - 16.0) * 255.0 / 219.0).round().clamp(0.0, 255.0) as u8;
            to_full[1][v] = ((f - 128.0) * 255.0 / 224.0 + 128.0).round().clamp(0.0, 255.0) as u8;
            to_video[0][v] = (f * 219.0 / 255.0 + 16.0).round() as u8;
            to_video[1][v] = ((f - 128.0) * 224.0 / 255.0 + 128.0).round() as u8;
        }
        Codec {
            w,
            h,
            yuv,
            bw0,
            bw1,
            bh,
            tables: [huff(&DC_LUM_BITS, &DC_VALS), huff(&AC_LUM_BITS, &AC_LUM_VALS), huff(&DC_CHR_BITS, &DC_VALS), huff(&AC_CHR_BITS, &AC_CHR_VALS)],
            enc: vec![0; bh * row_blocks * 64],
            eob: vec![0; bh * row_blocks],
            scan: Vec::new(),
            dec: vec![0; bh * row_blocks * 64],
            kind: vec![0; bh * row_blocks],
            planes: vec![0; bh * row_blocks * 64],
            to_full,
            to_video,
        }
    }

    /// Bytes in a frame of this codec's size and format.
    pub fn frame_len(&self) -> usize {
        self.w * self.h * if self.yuv { 2 } else { 4 }
    }

    /// The whole effect on one frame, in place: encode, overwrite bytes of the compressed image data, decode.
    pub fn damage(&mut self, frame: &mut [u8], amount: f64, qscale: i64, rng: &mut Rng) {
        if frame.len() != self.frame_len() {
            return;
        }
        let (mut jpg, start) = self.encode(frame, qscale);
        corrupt(&mut jpg, start, amount, rng);
        self.decode(&jpg, start, qscale, frame);
    }

    /// The frame as a JPEG file, and where its compressed image data starts.
    pub fn encode(&mut self, frame: &[u8], qscale: i64) -> (Vec<u8>, usize) {
        let (w, h, yuv, bw0, bw1) = (self.w, self.h, self.yuv, self.bw0, self.bw1);
        let (s0, s1) = (bw0 * 8, bw1 * 8);
        let row_blocks = bw0 + 2 * bw1;
        let q = quant_table(qscale);
        let mut fdiv = [0f32; 64];
        for (i, d) in fdiv.iter_mut().enumerate() {
            *d = 1.0 / (q[i] as f32 * AAN[i / 8] * AAN[i % 8] * 8.0);
        }
        let to_full = &self.to_full;

        // every row of blocks: colour planes for its eight picture rows, then transform and quantise
        let mut rows: Vec<(usize, &mut [i16], &mut [u8])> =
            self.enc.chunks_mut(row_blocks * 64).zip(self.eob.chunks_mut(row_blocks)).enumerate().map(|(by, (c, e))| (by, c, e)).collect();
        par(&mut rows, |(by, coef, eob)| {
            let mut px = vec![0u8; 8 * (s0 + 2 * s1)];
            let (p0, rest) = px.split_at_mut(8 * s0);
            let (p1, p2) = rest.split_at_mut(8 * s1);
            for i in 0..8 {
                let y = (*by * 8 + i).min(h - 1);
                let (r0, r1, r2) = (&mut p0[i * s0..(i + 1) * s0], &mut p1[i * s1..(i + 1) * s1], &mut p2[i * s1..(i + 1) * s1]);
                if yuv {
                    let src = &frame[y * w * 2..(y + 1) * w * 2];
                    for (x, p) in src.chunks_exact(4).enumerate() {
                        r0[2 * x] = to_full[0][p[0] as usize];
                        r0[2 * x + 1] = to_full[0][p[2] as usize];
                        r1[x] = to_full[1][p[1] as usize];
                        r2[x] = to_full[1][p[3] as usize];
                    }
                    let (l, c) = (r0[w - 1], (r1[w / 2 - 1], r2[w / 2 - 1]));
                    r0[w..].fill(l);
                    r1[w / 2..].fill(c.0);
                    r2[w / 2..].fill(c.1);
                } else {
                    let src = &frame[y * w * 4..(y + 1) * w * 4];
                    for (x, p) in src.chunks_exact(4).enumerate() {
                        let (r, g, b) = (p[0] as i32, p[1] as i32, p[2] as i32);
                        r0[x] = ((19595 * r + 38470 * g + 7471 * b + 32768) >> 16) as u8;
                        r1[x] = ((-11059 * r - 21709 * g + 32768 * b + 8_388_608 + 32767) >> 16).clamp(0, 255) as u8;
                        r2[x] = ((32768 * r - 27439 * g - 5329 * b + 8_388_608 + 32767) >> 16).clamp(0, 255) as u8;
                    }
                    let (a, b, c) = (r0[w - 1], r1[w - 1], r2[w - 1]);
                    r0[w..].fill(a);
                    r1[w..].fill(b);
                    r2[w..].fill(c);
                }
            }
            for (plane, stride, first, count) in [(&*p0, s0, 0, bw0), (&*p1, s1, bw0, bw1), (&*p2, s1, bw0 + bw1, bw1)] {
                for bx in 0..count {
                    let mut b = [0f32; 64];
                    for yy in 0..8 {
                        let src = &plane[yy * stride + bx * 8..yy * stride + bx * 8 + 8];
                        for xx in 0..8 {
                            b[yy * 8 + xx] = src[xx] as f32 - 128.0;
                        }
                    }
                    fdct(&mut b);
                    let z = &mut coef[(first + bx) * 64..(first + bx + 1) * 64];
                    let mut last = 0;
                    for k in 0..64 {
                        let n = ZIGZAG[k];
                        let v = near(b[n] * fdiv[n]).clamp(-1023, 1023) as i16;
                        z[k] = v;
                        if v != 0 {
                            last = k;
                        }
                    }
                    eob[first + bx] = last as u8;
                }
            }
        });
        drop(rows);

        // the file
        let mut out = Vec::with_capacity(w * h / 3 + 1024);
        out.extend_from_slice(&[0xFF, 0xD8]);
        out.extend_from_slice(&[0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
        out.extend_from_slice(&[0xFF, 0xDB, 0, 67, 0]);
        out.extend(ZIGZAG.iter().map(|&n| q[n] as u8));
        out.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, 3]);
        out.extend_from_slice(&[1, if yuv { 0x21 } else { 0x11 }, 0, 2, 0x11, 0, 3, 0x11, 0]);
        for (id, bits, vals) in [(0x00u8, &DC_LUM_BITS, &DC_VALS[..]), (0x10, &AC_LUM_BITS, &AC_LUM_VALS[..]), (0x01, &DC_CHR_BITS, &DC_VALS[..]), (0x11, &AC_CHR_BITS, &AC_CHR_VALS[..])] {
            let len = 2 + 1 + 16 + vals.len();
            out.extend_from_slice(&[0xFF, 0xC4, (len >> 8) as u8, len as u8, id]);
            out.extend_from_slice(bits);
            out.extend_from_slice(vals);
        }
        out.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
        let scan_start = out.len();

        // the compressed image data: one MCU after another, each block's DC as a difference from the last
        let mut bw = BitWriter { out, acc: 0, n: 0 };
        let hy = bw0 / bw1; // luma blocks per MCU
        let mut pred = [0i32; 3];
        let t = &self.tables;
        for my in 0..self.bh {
            let (coef, eob) = (&self.enc[my * row_blocks * 64..], &self.eob[my * row_blocks..]);
            for mx in 0..bw1 {
                for (c, first, count) in [(0, mx * hy, hy), (1, bw0 + mx, 1), (2, bw0 + bw1 + mx, 1)] {
                    let (dc, ac) = if c == 0 { (&t[0], &t[1]) } else { (&t[2], &t[3]) };
                    for b in first..first + count {
                        put_block(&mut bw, &coef[b * 64..b * 64 + 64], eob[b] as usize, &mut pred[c], dc, ac);
                    }
                }
            }
        }
        if bw.n > 0 {
            let pad = 8 - bw.n;
            bw.put((1 << pad) - 1, pad);
        }
        let mut out = bw.out;
        out.extend_from_slice(&[0xFF, 0xD9]);
        (out, scan_start)
    }

    /// Decode a file this codec encoded (damaged or not) into `out`, a frame of the same size and format.
    pub fn decode(&mut self, jpg: &[u8], scan_start: usize, qscale: i64, out: &mut [u8]) {
        let (w, yuv, bw0, bw1) = (self.w, self.yuv, self.bw0, self.bw1);
        let (s0, s1) = (bw0 * 8, bw1 * 8);
        let row_blocks = bw0 + 2 * bw1;

        // the scan's bytes without the stuffing; it ends at the first marker
        self.scan.clear();
        let end = jpg.len().saturating_sub(2);
        let mut i = scan_start.min(end);
        while i < end {
            let b = jpg[i];
            if b == 0xFF {
                if jpg[i + 1] != 0 {
                    break;
                }
                i += 1;
            }
            self.scan.push(b);
            i += 1;
        }
        let bytes = self.scan.len();
        self.scan.extend_from_slice(&[0; 8]);

        let q = quant_table(qscale);
        let mut qz = [0i32; 64];
        for (k, v) in qz.iter_mut().enumerate() {
            *v = q[ZIGZAG[k]];
        }
        self.kind.fill(0);
        let mut r = BitReader { d: &self.scan, pos: 0, end: bytes };
        let hy = bw0 / bw1;
        // the DC values start at 1024 (mid-grey once divided by 8), so no 128 is added after the transform
        let mut last_dc = [1024i32; 3];
        let t = &self.tables;
        'scan: for my in 0..self.bh {
            for mx in 0..bw1 {
                if r.pos > bytes * 8 {
                    break 'scan; // read past the end of the data
                }
                for (c, first, count) in [(0, mx * hy, hy), (1, bw0 + mx, 1), (2, bw0 + bw1 + mx, 1)] {
                    let (dc, ac) = if c == 0 { (&t[0], &t[1]) } else { (&t[2], &t[3]) };
                    for b in my * row_blocks + first..my * row_blocks + first + count {
                        let blk = &mut self.dec[b * 64..b * 64 + 64];
                        blk.fill(0);
                        match read_block(&mut r, blk, &mut last_dc[c], dc, ac, &qz) {
                            Ok(full) => self.kind[b] = 1 + full as u8,
                            Err(()) => break 'scan,
                        }
                    }
                }
            }
        }

        // blocks -> picture buffer -> frame. Blocks the scan never reached keep what the buffer held.
        let (dec, kind, to_video) = (&self.dec, &self.kind, &self.to_video);
        let bpp = if yuv { 2 } else { 4 };
        let mut rows: Vec<(usize, &mut [u8], &mut [u8])> =
            self.planes.chunks_mut(row_blocks * 64).zip(out.chunks_mut(8 * w * bpp)).enumerate().map(|(by, (p, o))| (by, p, o)).collect();
        par(&mut rows, |(by, planes, out)| {
            let (p0, rest) = planes.split_at_mut(8 * s0);
            let (p1, p2) = rest.split_at_mut(8 * s1);
            for (plane, stride, first, count) in [(&mut *p0, s0, 0, bw0), (&mut *p1, s1, bw0, bw1), (&mut *p2, s1, bw0 + bw1, bw1)] {
                for bx in 0..count {
                    let b = *by * row_blocks + first + bx;
                    let blk = &dec[b * 64..b * 64 + 64];
                    match kind[b] {
                        0 => {}
                        1 => {
                            let v = idct_flat(blk[0]);
                            for yy in 0..8 {
                                plane[yy * stride + bx * 8..yy * stride + bx * 8 + 8].fill(v);
                            }
                        }
                        _ => {
                            let mut full = [0i16; 64];
                            full.copy_from_slice(blk);
                            idct_put(&mut full, &mut plane[bx * 8..], stride);
                        }
                    }
                }
            }
            for (i, o) in out.chunks_exact_mut(w * bpp).enumerate() {
                let (r0, r1, r2) = (&p0[i * s0..], &p1[i * s1..], &p2[i * s1..]);
                if yuv {
                    for (x, p) in o.chunks_exact_mut(4).enumerate() {
                        p[0] = to_video[0][r0[2 * x] as usize];
                        p[1] = to_video[1][r1[x] as usize];
                        p[2] = to_video[0][r0[2 * x + 1] as usize];
                        p[3] = to_video[1][r2[x] as usize];
                    }
                } else {
                    for (x, p) in o.chunks_exact_mut(4).enumerate() {
                        let (y, cb, cr) = (r0[x] as i32, r1[x] as i32 - 128, r2[x] as i32 - 128);
                        p[0] = (y + ((91881 * cr + 32768) >> 16)).clamp(0, 255) as u8;
                        p[1] = (y - ((22554 * cb + 46802 * cr + 32768) >> 16)).clamp(0, 255) as u8;
                        p[2] = (y + ((116130 * cb + 32768) >> 16)).clamp(0, 255) as u8;
                        p[3] = 255;
                    }
                }
            }
        });
    }
}

/// Milliseconds for the whole effect (encode, damage, decode) on one frame of this size, measured over `n` frames
/// of a moving test picture.
pub fn bench(w: u32, h: u32, yuv: bool, n: u32) -> f64 {
    let frames = crate::selftest::test_frames(w, h, 4);
    let frames: Vec<Vec<u8>> = if yuv { frames.iter().map(|f| f.chunks_exact(4).flat_map(|p| [p[1], p[0]]).collect()).collect() } else { frames };
    let mut codec = Codec::new(w, h, yuv);
    let mut rng = Rng(SEED);
    let t = std::time::Instant::now();
    for k in 0..n as usize {
        let mut f = frames[k % frames.len()].clone();
        codec.damage(&mut f, 0.5, 16, &mut rng);
        std::hint::black_box(&f);
    }
    t.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64
}

// ---- the stage: frames in, damaged frames out, on its own thread --------------------------------------------

pub struct Stage {
    input: SyncSender<Vec<u8>>,
    frame: Arc<Mutex<Option<Vec<u8>>>>,
    knobs: Arc<Mutex<(f64, i64)>>,
}

impl Stage {
    pub fn start(w: u32, h: u32, yuv: bool) -> Self {
        let (input, rx) = sync_channel::<Vec<u8>>(1);
        let frame = Arc::new(Mutex::new(None));
        let knobs = Arc::new(Mutex::new((0.0, 16)));
        let (f2, k2) = (frame.clone(), knobs.clone());
        let work = move || {
            let mut codec = Codec::new(w, h, yuv);
            let mut rng = Rng(SEED);
            while let Ok(mut f) = rx.recv() {
                let (amount, q) = *k2.lock().unwrap_or_else(|p| p.into_inner());
                codec.damage(&mut f, amount, q, &mut rng);
                *f2.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
            }
        };
        let _ = std::thread::Builder::new().name("bummybend-jpeg".into()).spawn(work);
        Stage { input, frame, knobs }
    }
    /// AMOUNT and the quantiser scale (see `quality`), read for every frame.
    pub fn set(&self, amount: f64, qscale: i64) {
        *self.knobs.lock().unwrap_or_else(|p| p.into_inner()) = (amount, qscale);
    }
    /// The newest frame wins: the encoder is never fed a backlog.
    pub fn push(&self, frame: Vec<u8>) {
        let _ = self.input.try_send(frame);
    }
    pub fn latest(&self) -> Option<Vec<u8>> {
        self.frame.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, yuv: bool, seed: u64) -> Vec<u8> {
        let mut rng = Rng(seed | 1);
        let mut f = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let n = (rng.below(24)) as i32 - 12;
                let (a, b, c) = ((x * 255 / w) as i32, (y * 255 / h) as i32, (((x / 16 + y / 16) % 2) * 160 + 40) as i32);
                let px = |v: i32| (v + n).clamp(if yuv { 16 } else { 0 }, if yuv { 235 } else { 255 }) as u8;
                if yuv {
                    f.extend_from_slice(&[px(c), if x % 2 == 0 { px(a / 2 + 64) } else { px(b / 2 + 64) }]);
                } else {
                    f.extend_from_slice(&[px(a), px(b), px(c), 255]);
                }
            }
        }
        f
    }

    #[test]
    fn huffman_tables_are_complete() {
        let ac: Vec<u8> = (0..16u8).flat_map(|r| (1..=10u8).map(move |s| (r << 4) | s)).chain([0x00, 0xF0]).collect();
        for (bits, vals, want) in [(&AC_LUM_BITS, &AC_LUM_VALS[..], &ac[..]), (&AC_CHR_BITS, &AC_CHR_VALS[..], &ac[..]), (&DC_LUM_BITS, &DC_VALS[..], &DC_VALS[..]), (&DC_CHR_BITS, &DC_VALS[..], &DC_VALS[..])] {
            assert_eq!(bits.iter().map(|&b| b as usize).sum::<usize>(), vals.len());
            let (mut a, mut b) = (vals.to_vec(), want.to_vec());
            a.sort();
            b.sort();
            assert_eq!(a, b, "every symbol exactly once");
            let kraft: f64 = bits.iter().enumerate().map(|(i, &n)| n as f64 / (1u64 << (i + 1)) as f64).sum();
            assert!(kraft < 1.0, "a prefix code with the all-ones code left unused");
            // every code decodes back to its symbol
            let h = huff(bits, vals);
            for &s in vals {
                let e = h.lut[(h.code[s as usize] as usize) << (16 - h.len[s as usize])];
                assert_eq!((e >> 8, e & 0xFF), (h.len[s as usize] as u16, s as u16));
            }
        }
    }

    #[test]
    fn transform_matches_the_dct_definition() {
        let mut rng = Rng(7);
        for _ in 0..20 {
            let px: [f32; 64] = std::array::from_fn(|_| rng.below(256) as f32 - 128.0);
            let mut fast = px;
            fdct(&mut fast);
            for v in 0..8 {
                for u in 0..8 {
                    let c = |k: usize| if k == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                    let mut sum = 0f64;
                    for y in 0..8 {
                        for x in 0..8 {
                            sum += px[y * 8 + x] as f64
                                * ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.0).cos()
                                * ((2 * y + 1) as f64 * v as f64 * std::f64::consts::PI / 16.0).cos();
                        }
                    }
                    let want = 0.25 * c(u) * c(v) * sum;
                    let got = fast[v * 8 + u] / (AAN[v] * AAN[u] * 8.0);
                    assert!((want - got as f64).abs() < 0.01, "coefficient {u},{v}: {want} vs {got}");
                }
            }
            // and back through the decoder's transform: whole-number coefficients of a block of pixels 0..255
            let mut coef = [0i16; 64];
            for (i, c) in coef.iter_mut().enumerate() {
                *c = near(fast[i] / (AAN[i / 8] * AAN[i % 8] * 8.0)) as i16;
            }
            coef[0] += 1024;
            let mut back = [0u8; 64];
            idct_put(&mut coef, &mut back, 8);
            for i in 0..64 {
                assert!((back[i] as f32 - (px[i] + 128.0)).abs() <= 2.0, "pixel {i}: {} vs {}", back[i], px[i] + 128.0);
            }
        }
    }

    #[test]
    fn a_runaway_dc_value_wraps_like_ffmpegs() {
        // in range: an eighth of the value; past 4095 the 16-bit row wraps to negative (black), then comes back
        assert_eq!([idct_flat(0), idct_flat(1024), idct_flat(2040), idct_flat(4000)], [0, 128, 255, 255]);
        assert_eq!([idct_flat(4096), idct_flat(8191), idct_flat(8192 + 1024), idct_flat(-1024)], [0, 0, 128, 0]);
    }

    #[test]
    fn an_undamaged_file_decodes_to_the_picture() {
        // sizes that fill whole blocks and sizes that need padding, in both frame formats
        for (w, h, yuv) in [(64, 48, false), (64, 36, false), (72, 44, false), (64, 48, true), (96, 36, true), (80, 44, true)] {
            let f = picture(w, h, yuv, 3);
            let mut c = Codec::new(w as u32, h as u32, yuv);
            let (jpg, start) = c.encode(&f, 2);
            assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
            assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
            assert!(jpg[start..jpg.len() - 2].windows(2).all(|p| p[0] != 0xFF || p[1] == 0), "no markers inside the image data");
            let mut out = vec![0u8; f.len()];
            c.decode(&jpg, start, 2, &mut out);
            let diff: f64 = f.iter().zip(&out).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / f.len() as f64;
            assert!(diff < 4.0, "{w}x{h} yuv={yuv}: mean difference {diff}");
        }
    }

    #[test]
    fn coarser_quality_makes_a_smaller_file() {
        let f = picture(128, 96, false, 5);
        let mut c = Codec::new(128, 96, false);
        let sizes: Vec<usize> = [2, 8, 16, 31].iter().map(|&q| c.encode(&f, q).0.len()).collect();
        assert!(sizes.windows(2).all(|p| p[0] > p[1]), "{sizes:?}");
    }

    #[test]
    fn damaged_files_always_decode_to_a_full_frame() {
        for (w, h, yuv) in [(96usize, 72usize, false), (96, 72, true), (80, 44, false)] {
            let mut c = Codec::new(w as u32, h as u32, yuv);
            let mut rng = Rng(11);
            let mut changed = 0;
            for n in 0..300u64 {
                let f = picture(w, h, yuv, 100 + n);
                let q = 2 + (n as i64 % 30);
                let (mut jpg, start) = c.encode(&f, q);
                let clean = jpg.clone();
                corrupt(&mut jpg, start, (n % 11) as f64 / 10.0, &mut rng);
                changed += (jpg != clean) as usize;
                // the damage never touches the headers or the file's structure
                assert_eq!(&jpg[..start], &clean[..start]);
                assert!(jpg[start..jpg.len() - 2].windows(2).all(|p| p[0] != 0xFF || p[1] == 0));
                let mut out = vec![7u8; f.len()];
                c.decode(&jpg, start, q, &mut out);
                if !yuv {
                    assert!(out.chunks_exact(4).all(|p| p[3] == 255));
                }
            }
            assert!(changed > 200);
        }
    }

    #[test]
    fn a_scan_that_stops_keeps_the_previous_picture_below() {
        let (w, h) = (96usize, 96usize);
        let mut c = Codec::new(w as u32, h as u32, false);
        let a = picture(w, h, false, 1);
        let (jpg, start) = c.encode(&a, 2);
        let mut first = vec![0u8; a.len()];
        c.decode(&jpg, start, 2, &mut first);
        // a second, different picture cut off halfway through its data: the decoder runs out and stops
        let b: Vec<u8> = a.chunks_exact(4).flat_map(|p| [255 - p[0], 255 - p[1], 255 - p[2], 255]).collect();
        let (jpg, start) = c.encode(&b, 2);
        let cut = start + (jpg.len() - start) / 2;
        let mut short = jpg[..cut].to_vec();
        if short[cut - 1] == 0xFF {
            short.push(0);
        }
        short.extend_from_slice(&[0xFF, 0xD9]);
        let mut second = vec![0u8; a.len()];
        c.decode(&short, start, 2, &mut second);
        let row = |f: &[u8], y: usize| f[y * w * 4..(y + 1) * w * 4].to_vec();
        let near_to = |x: &[u8], y: &[u8]| x.iter().zip(y).map(|(a, b)| (*a as i32 - *b as i32).abs()).sum::<i32>() as f64 / x.len() as f64;
        assert!(near_to(&row(&second, 4), &row(&b, 4)) < 6.0, "the top is the new picture");
        assert_eq!(row(&second, h - 4), row(&first, h - 4), "the bottom is still the old one");
    }

    #[test]
    fn the_stage_returns_frames() {
        let (w, h) = (64usize, 48usize);
        let s = Stage::start(w as u32, h as u32, false);
        s.set(0.5, 16);
        let mut got = None;
        for n in 0..200 {
            s.push(picture(w, h, false, n));
            std::thread::sleep(std::time::Duration::from_millis(5));
            if let Some(f) = s.latest() {
                got = Some(f);
                break;
            }
        }
        assert_eq!(got.expect("a frame came back").len(), w * h * 4);
    }

    /// The same damaged files through ffmpeg's MJPEG decoder and through ours (needs ffmpeg on the PATH):
    /// `cargo test -p bummycore --release jpeg_matches_ffmpeg -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn jpeg_matches_ffmpeg() {
        use std::process::{Command, Stdio};
        let dir = std::env::temp_dir().join(format!("bummybend-jpeg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut rng = Rng(21);
        let (mut worst, mut total, mut stopped) = (1.0f64, 0, 0);
        for n in 0..60u64 {
            let (w, h, yuv) = [(320usize, 240usize, false), (320, 240, true), (200, 132, false)][n as usize % 3];
            let f = picture(w, h, yuv, 500 + n);
            let mut c = Codec::new(w as u32, h as u32, yuv);
            let q = [2, 8, 16, 31][(n / 3) as usize % 4];
            let (mut jpg, start) = c.encode(&f, q);
            corrupt(&mut jpg, start, [0.0, 0.2, 0.5, 1.0][(n / 12) as usize % 4], &mut rng);
            let mut ours = vec![0u8; f.len()];
            c.decode(&jpg, start, q, &mut ours);
            let path = dir.join(format!("{n}.jpg"));
            std::fs::write(&path, &jpg).unwrap();
            let fmt = if yuv { "yuyv422" } else { "rgba" };
            let theirs = Command::new("ffmpeg")
                .args(["-v", "quiet", "-err_detect", "ignore_err", "-f", "mjpeg", "-i"])
                .arg(&path)
                .args(if yuv { &["-vf", "scale=in_range=pc:out_range=tv"][..] } else { &[][..] })
                .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", fmt, "-"])
                .stderr(Stdio::null())
                .output()
                .expect("ffmpeg runs")
                .stdout;
            assert_eq!(theirs.len(), ours.len(), "file {n}: ffmpeg decoded a {w}x{h} frame");
            if std::env::var_os("BUMMY_JPEG_KEEP").is_some() {
                std::fs::write(dir.join(format!("{n}.ours")), &ours).unwrap();
                std::fs::write(dir.join(format!("{n}.theirs")), &theirs).unwrap();
            }
            // compare the rows our scan reached (below that, a lone file has no previous picture to keep)
            let row_blocks = c.bw0 + 2 * c.bw1;
            let reached = c.kind.chunks(row_blocks).take_while(|r| r.iter().all(|&k| k != 0)).count();
            stopped += (reached < c.bh) as usize;
            let bpp = if yuv { 2 } else { 4 };
            let rows = (reached * 8).min(h);
            if rows == 0 {
                continue;
            }
            let (a, b) = (&ours[..rows * w * bpp], &theirs[..rows * w * bpp]);
            let close = a.iter().zip(b).filter(|(x, y)| (**x as i32 - **y as i32).abs() <= 6).count() as f64 / a.len() as f64;
            worst = worst.min(close);
            total += 1;
            if close < 0.98 {
                println!("file {n} ({w}x{h} yuv={yuv} q={q}): {:.1}% of bytes within 6, {rows} rows compared", close * 100.0);
            }
        }
        if std::env::var_os("BUMMY_JPEG_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        } else {
            println!("kept {}", dir.display());
        }
        println!("{total} files compared, {stopped} stopped early; worst match {:.2}% of bytes within 6 of ffmpeg's", worst * 100.0);
        assert!(worst > 0.995);
    }

    /// `cargo test -p bummycore --release jpeg_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn jpeg_speed() {
        for (w, h, yuv) in [(1280usize, 720usize, false), (1920, 1080, false), (1280, 720, true), (1920, 1080, true)] {
            let f = picture(w, h, yuv, 9);
            let mut c = Codec::new(w as u32, h as u32, yuv);
            let mut out = vec![0u8; f.len()];
            let mut rng = Rng(5);
            let t = std::time::Instant::now();
            let mut bytes = 0;
            for _ in 0..30 {
                let (mut jpg, start) = c.encode(&f, 16);
                corrupt(&mut jpg, start, 0.5, &mut rng);
                c.decode(&jpg, start, 16, &mut out);
                bytes += jpg.len();
            }
            println!("{w}x{h} yuv={yuv}: {:.1} ms a frame, {} KB a file", t.elapsed().as_secs_f64() * 1000.0 / 30.0, bytes / 30 / 1024);
        }
    }
}
