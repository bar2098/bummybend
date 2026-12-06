//! Everything the GPU needs for one frame, computed on the CPU. A line-for-line port of `Derived` in
//! bummybend/effects.py: the golden test (desktop --golden) checks the two give the same numbers.
use std::f64::consts::PI;

use crate::meta::META;
use crate::patch::Patch;
use crate::pyrandom::PyRandom;

/// Python's round(): halves go to the even neighbour.
fn rnd(v: f64) -> f64 {
    v.round_ties_even()
}
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
fn exp_lerp(a: f64, b: f64, t: f64) -> f64 {
    lerp(a.ln(), b.ln(), t).exp()
}
fn warmup(memory: f64) -> f64 {
    ((memory.max(256.0).min(2048.0) as i64) / 32 * 32) as f64
}

/// How the frame's bytes become samples (see `Layout` in effects.py).
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub w: i64,
    pub h: i64,
    pub yuv: bool,
    pub nb: i64,
    pub sb: i64,
    pub c: i64,
    pub pl: i64,
    pub ns: i64,
    pub l: i64,
    pub rows: i64,
    pub unit: i64,
    pub words: i64,
}

impl Layout {
    pub fn new(p: &Patch, w: u32, h: u32) -> Self {
        let (w, h) = (w as i64, h as i64);
        let yuv = p.yuv;
        let bpp = if yuv { 2 } else { 3 };
        let nb = w * h * bpp;
        let sb = META.sample_bytes(&p.enc) as i64;
        let c = if (1..=3).contains(&p.channels) { p.channels as i64 } else { 3 };
        let pl = (nb / sb) / c;
        let l = ((w * bpp) / (sb * c)).max(1);
        Layout { w, h, yuv, nb, sb, c, pl, ns: pl * c, l, rows: (pl / l).max(1),
                 unit: if c == 1 && sb == 1 && !yuv { 3 } else { 1 },
                 words: if yuv { nb / 4 } else { w * h } }
    }
}

pub struct Derived {
    pub lay: Layout,
    pub fx: Vec<[f32; 4]>,
    pub active: Vec<String>,
    pub read_side: bool,
    pub byte_side: bool,
    pub edits: bool,
    pub show_side: bool,
    pub dram: bool,
    pub taps: Vec<[f32; 2]>,
    pub hsync_rows: Option<Vec<u32>>,
    pub loop_span: i64,
    pub decode: Vec<f32>,
}

impl Derived {
    pub fn new(p: &Patch, w: u32, h: u32, frame: u64, hist_count: usize) -> Self {
        let lay = Layout::new(p, w, h);
        let c = &META.c;
        let (n, l, pl, nb) = (lay.ns as f64, lay.l as f64, lay.pl, lay.nb as f64);
        let (wf, hf) = (lay.w as f64, lay.h as f64);
        let framef = frame as f64;
        let base: u64 = if p.drift { frame * lay.ns as u64 } else { 0 };
        let mut fx = vec![[0f32; 4]; c.FX_VEC4];
        let g = |name: &str| p.g(name);

        let mut active = Vec::new();
        for name in &META.chain {
            if name == "spectral" {
                if p.any_on(META.set("SPECTRAL")) {
                    active.push(name.clone());
                }
            } else if p.on(name) {
                active.push(name.clone());
            }
        }
        let read_side = p.any_on(META.set("READ_SIDE")) || p.on("drive");
        let byte_side = p.any_on(META.set("BYTE_SIDE")) || p.on("carry") || p.out_codec() != p.enc;
        let edits = p.any_on(META.set("EDITS"));
        let show_side = p.any_on(META.set("SHOW_SIDE"));
        let dram = p.on("dram");

        let phase = |period: f64| (base as f64 / period) % 1.0;
        let slot = |name: &str| if name == "bitdelay_d" { c.BITDELAY_D } else { META.slot[name] } * 2;
        let mut put2 = |name: &str, a: [f64; 4], b: [f64; 4]| {
            let s = slot(name);
            fx[s] = a.map(|v| v as f32);
            fx[s + 1] = b.map(|v| v as f32);
        };
        const Z: [f64; 4] = [0.0; 4];
        let b2f = |b: bool| if b { 1.0 } else { 0.0 };

        // ---- read side
        let (a, x) = (g("skip"), g("skip_x"));
        put2("skip", [a, ((rnd(a * a * nb * 0.25) + rnd(x * 5.0)) as i64 % lay.nb) as f64, 0.0, 0.0], Z);
        let (a, x) = (g("split"), g("split_x"));
        let o = rnd(a * a * wf * 0.08).max(1.0);
        put2("split", [a, x, rnd(o * (x * PI).cos()), rnd(o * (x * PI).sin())], Z);
        let (a, x) = (g("bitdelay"), g("bitdelay_x"));
        let avail = (hist_count as i64 - 1).min(c.HMAX as i64 - 1).max(0) as f64;
        let d: Vec<f64> = (0..8).map(|b| avail.min(rnd(a * 2.0 * lerp(7.0 - b as f64, b as f64, x)))).collect();
        put2("bitdelay", [a, 0.0, 0.0, 0.0], Z);
        put2("bitdelay_d", [d[0], d[1], d[2], d[3]], [d[4], d[5], d[6], d[7]]);
        let (a, x) = (g("xorold"), g("xorold_x"));
        put2("xorold", [a, avail.min(1.0 + rnd(x * (c.HMAX as f64 - 2.0))), 0.0, 0.0], Z);
        let (a, x) = (g("xor2"), g("xor2_x"));
        let per = exp_lerp(nb * 1.5, l / 6.0, x);
        put2("xor2", [a, per, phase(per), a], Z);

        // ---- samples
        let (a, x) = (g("skew"), g("skew_x"));
        put2("skew", [a, x, (a * a * 30.0 * (0.2 + 1.6 * x) * l / (wf * 3.0)).max(0.02), 0.0], Z);
        let (a, x) = (g("slip"), g("slip_x"));
        let s = ((framef * a * a * lay.rows as f64 * 0.06).floor() as i64 * lay.l + (framef * a * x * 9.0).floor() as i64) % pl;
        put2("slip", [a, x, s as f64, 0.0], Z);
        let (a, x) = (g("jitter"), g("jitter_x"));
        put2("jitter", [a, x, 0.03 + 0.97 * x * x, (a * l * 0.35).floor()], Z);
        for name in ["mul2", "add2"] {
            let (a, x) = (g(name), g(&format!("{name}_x")));
            put2(name, [a, (rnd(x * pl as f64) as i64 % pl) as f64, 0.0, 0.0], Z);
        }
        let (a, x) = (g("audmix"), g("audmix_x"));
        put2("audmix", [a, exp_lerp(1.0, l * 4.0, x), c.AUDIO_N as f64, 0.0], Z);
        let (a, x) = (g("soundloop"), g("soundloop_x"));
        let lines = rnd(exp_lerp(1.0, lay.rows as f64, x)).max(1.0) as i64;
        let span = pl.min(lines * lay.l);
        put2("soundloop", [a, span as f64, c.AUDIO_N as f64, 0.0], Z);

        let (a, x) = (g("crush"), g("crush_x"));
        let hd = 1 + (a * a * 40.0).floor() as u64;
        let bits = rnd(8.0 - a * x * 7.5).max(1.0);
        put2("crush", [a, hd as f64, 2f64.powf(bits - 1.0), ((base / lay.unit as u64) % hd) as f64], Z);
        let (a, x) = (g("smear"), g("smear_x"));
        let fc = 0.45 * (1.0 - a).powf(2.5) + 0.004;
        let (gg, k) = ((PI * fc.min(0.49)).tan(), 2.0 - 1.96 * x);
        put2("smear", [a, gg, k, warmup(8.0 / (gg * k + 1e-6))], [0.0, 1.0, 0.0, 0.0]);
        let (a, x) = (g("edge"), g("edge_x"));
        let fc = 0.003 + 0.2 * a * a;
        let (gg, k) = ((PI * fc.min(0.49)).tan(), 2.0 - 1.96 * x);
        put2("edge", [a, gg, k, warmup(8.0 / (gg * k + 1e-6))], [1.0, a * a * 2.5, 1.0 - a, 0.0]);
        let (a, x) = (g("ring"), g("ring_x"));
        let per = exp_lerp(n * 2.0, l / 24.0, x);
        put2("ring", [a, per, phase(per), 0.0], Z);
        let wu = 1024.0;
        let (a, x) = (g("phaser"), g("phaser_x"));
        let per = exp_lerp(n * 4.0, l * 0.25, x);
        put2("phaser", [a, 255.0 * (0.35 + 0.65 * a), 0.9 * a, per], [phase(per), wu, 0.0, 0.0]);
        let (a, x) = (g("wah"), g("wah_x"));
        let per = exp_lerp(n * 4.0, l * 0.25, x);
        put2("wah", [a, 0.3 + 0.7 * a, 1.0 + 7.0 * a, per], [phase(per), wu, 0.0, 0.0]);
        let (a, x) = (g("wobble"), g("wobble_x"));
        let per = l * exp_lerp(120.0, 0.8, x);
        put2("wobble", [a, a * (l / lay.unit as f64) * 0.05, per, phase(per)], Z);
        let (a, x) = (g("tape"), g("tape_x"));
        let (p1, p2) = (exp_lerp(n * 2.0, l * 2.0, x), l * 0.37);
        put2("tape", [a, a * a * l * 1.5, p1, phase(p1)], [a * x * l * 0.015, p2, phase(p2), 0.0]);
        let (a, x) = (g("echo"), g("echo_x"));
        let dd = rnd(exp_lerp(3.0, n * 0.75, x)).max(1.0).min(n - 1.0).trunc();
        let decay = 0.8 * a;
        let kk = if decay <= 0.0 { 1.0 } else { ((0.004f64.ln() / decay.ln()).ceil() + 1.0).min(64.0).trunc() };
        put2("echo", [a, dd, decay, kk], Z);
        let (a, x) = (g("reverb"), g("reverb_x"));
        put2("reverb", [a, c.TAPS as f64, a * 0.9, 1.0 - a * 0.45], Z);
        let taps = reverb_taps(x, l);
        let (a, x) = (g("stutter"), g("stutter_x"));
        put2("stutter", [a, rnd(exp_lerp(l / 8.0, l * 24.0, x)).max(3.0), 0.65 * a, 0.0], Z);
        let (a, x) = (g("scatter"), g("scatter_x"));
        put2("scatter", [a, rnd(exp_lerp(l / 16.0, l * 12.0, x)).max(3.0), (a * a * 0.5).min(1.0), 0.0], Z);
        let (a, x) = (g("reverse"), g("reverse_x"));
        put2("reverse", [a, rnd(exp_lerp(l / 8.0, l * 24.0, x)).max(3.0), 0.6 * a, 0.0], Z);
        let (a, x) = (g("sort"), g("sort_x"));
        put2("sort", [a, 1.0 - 2.0 * a, 2f64.powf(rnd(lerp(4.0, 8.0, x))), 0.0], Z);
        // FFT
        let (a, x) = (g("fshift"), g("fshift_x"));
        put2("fshift", [a, rnd(a * a * 64.0) * if x >= 0.5 { 1.0 } else { -1.0 }, 0.0, 0.0], Z);
        let (a, x) = (g("fblur"), g("fblur_x"));
        put2("fblur", [a, 1.0 + rnd(x * 15.0), 0.0, 0.0], Z);
        for name in ["ffreeze", "fphase", "vocode"] {
            put2(name, [g(name), g(&format!("{name}_x")), 0.0, 0.0], Z);
        }
        // channels
        let (a, x) = (g("chdelay"), g("chdelay_x"));
        put2("chdelay", [a, rnd(a * a * pl as f64 * 0.25), rnd(x * (lay.c - 1) as f64).min((lay.c - 1) as f64), 0.0], Z);
        let (a, x) = (g("chswap"), g("chswap_x"));
        let per = exp_lerp(n * 1.5, l / 4.0, x);
        put2("chswap", [a, per, phase(per), a], Z);
        let (a, x) = (g("melt"), g("melt_x"));
        let drip = (rnd(x * 3.0) as i64 * lay.l + if x > 0.05 { lay.unit } else { 0 }) % lay.ns.max(1);
        put2("melt", [a, a * a * 1.2, drip as f64, 0.0], Z);

        // ---- written bytes
        const MASKS: [f64; 9] = [1.0, 3.0, 7.0, 15.0, 31.0, 63.0, 127.0, 128.0, 255.0];
        let band = |x: f64| exp_lerp(nb * 1.5, l / 6.0, x);
        let (a, x) = (g("xor"), g("xor_x"));
        let per = band(x);
        put2("xor", [a, per, phase(per), 0.2 + 0.6 * a], [MASKS[((a * 9.0) as usize).min(8)], 0.0, 0.0, 0.0]);
        let (a, x) = (g("rotbits"), g("rotbits_x"));
        let per = band(x);
        put2("rotbits", [a, per, phase(per), 0.2 + 0.8 * a], [1.0 + (a * 7.0).trunc().min(6.0), 0.0, 0.0, 0.0]);
        let (a, x) = (g("carry"), g("carry_x"));
        let per = band(x);
        put2("carry", [a, per, phase(per), 0.25 + 0.75 * a], [1.0 + rnd(a * 126.0), 0.0, 0.0, 0.0]);
        let (a, x, y) = (g("replace"), g("replace_x"), p.gd("replace_y", 0.0));
        put2("replace", [a, rnd(x * 255.0), rnd(y * 255.0), rnd(a * a * 64.0)], Z);
        for name in ["insert", "delete"] {
            let (a, x) = (g(name), g(&format!("{name}_x")));
            put2(name, [a, a * a * 6e-5, 1.0 + rnd(x * x * 47.0), ((frame / 15) & 0xFFFF) as f64], Z);
        }
        let (a, x) = (g("wordpad"), g("wordpad_x"));
        put2("wordpad", [a, rnd(x * 255.0), a, 0.0], Z);
        for name in ["swapnib", "graycode"] {
            let (a, x) = (g(name), g(&format!("{name}_x")));
            let per = band(x);
            put2(name, [a, per, phase(per), 0.15 + 0.85 * a], Z);
        }
        let (a, x) = (g("shiftbits"), g("shiftbits_x"));
        put2("shiftbits", [a, 1.0 + (a * 7.0).trunc().min(6.0), b2f(x >= 0.5), 0.0], Z);
        let (a, x) = (g("xorcount"), g("xorcount_x"));
        let per = exp_lerp(nb * 1.5, l / 2.0, 0.5);
        put2("xorcount", [a, per, phase(per), 0.15 + 0.85 * a], [exp_lerp(1.0 / (l * 2.0), 1.0, x), 0.0, 0.0, 0.0]);
        for name in ["dropnth", "dupnth"] {
            let (a, x) = (g(name), g(&format!("{name}_x")));
            put2(name, [a, 2.0 + rnd(x * x * l * 4.0), a, 0.0], Z);
        }
        let (a, x) = (g("bayer"), g("bayer_x"));
        put2("bayer", [a, rnd(8.0 - a * 7.0).max(1.0), 1.0 + (x * 3.0).trunc().min(2.0), 0.0], Z);
        let (a, x) = (g("randdither"), g("randdither_x"));
        put2("randdither", [a, rnd(8.0 - a * 7.0).max(1.0), x, 0.0], Z);
        let (a, x) = (g("diffuse"), g("diffuse_x"));
        put2("diffuse", [a, rnd(exp_lerp(48.0, 1.0, a)), 0.5 + 0.5 * x, 512.0], Z);
        let (a, x) = (g("pixfmt"), g("pixfmt_x"));
        let per = exp_lerp(hf * 1.5, 4.0, 0.5);
        put2("pixfmt", [a, (x * 6.0).trunc().min(5.0), per, phase(per)], Z);

        // ---- hardware faults
        let nbits = ((64 - ((lay.nb - 1) as u64).leading_zeros()) as f64).max(1.0);
        let bit = |v: f64| (v * nbits).trunc().min(nbits - 1.0);
        let per = exp_lerp(nb * 1.5, nb / 64.0, 0.5);
        let (a, x, y) = (g("addrstuck"), g("addrstuck_x"), p.gd("addrstuck_y", 0.0));
        put2("addrstuck", [a, per, phase(per), a], [bit(x), b2f(y >= 0.5), 0.0, 0.0]);
        for name in ["addrswap", "addrbridge"] {
            let (a, x, y) = (g(name), g(&format!("{name}_x")), p.gd(&format!("{name}_y"), 0.7));
            put2(name, [a, per, phase(per), a], [bit(x), bit(y), 0.0, 0.0]);
        }
        let (a, x) = (g("addraudio"), g("addraudio_x"));
        put2("addraudio", [a, bit(x), 0.6 - 1.2 * a, 0.0], Z);
        for name in ["datalow", "datahigh"] {
            let (a, x, y) = (g(name), g(&format!("{name}_x")), p.gd(&format!("{name}_y"), 1.0));
            put2(name, [a, per, phase(per), a], [(x * 8.0).trunc().min(7.0), (y * 4.0).trunc().min(3.0), 0.0, 0.0]);
        }
        let (a, x) = (g("dram"), g("dram_x"));
        put2("dram", [a, exp_lerp(2.0, 900.0, x), 0.0, ((frame / 4) & 0xFFFF) as f64], Z);
        let (a, x, y) = (g("tmdserr"), g("tmdserr_x"), p.gd("tmdserr_y", 1.0));
        put2("tmdserr", [a, a * a * 0.35, 1.0 + rnd(x * x * 96.0), (y * 4.0).trunc().min(3.0)], Z);
        let (a, x, y) = (g("tmdsdrop"), g("tmdsdrop_x"), p.gd("tmdsdrop_y", 0.0));
        put2("tmdsdrop", [a, a * a * 0.5, 4.0 + rnd(x * x * wf * 2.0), (y * 4.0).trunc().min(3.0)], Z);
        let (a, x) = (g("hsync"), g("hsync_x"));
        put2("hsync", [a, 0.0, 0.0, 0.0], Z);
        let hsync_rows = (a > 0.0).then(|| {
            let mut r = PyRandom::new(frame * 7919 + 13);
            let slip = rnd(x * wf * 0.5) as i64;
            let mut off = 0i64;
            (0..lay.h).map(|_| {
                let here = off;
                if r.random() < a * a * 0.04 {
                    off += lay.w + slip;
                }
                here as u32
            }).collect()
        });
        let (a, x, y) = (g("linebuf"), g("linebuf_x"), p.gd("linebuf_y", 0.3));
        let perr = exp_lerp(hf * 1.5, 8.0, 0.4);
        let lb = rnd(wf * (0.1 + 0.85 * x)).max(8.0);
        put2("linebuf", [a, lb, rnd(lb * (0.5 + 3.0 * y)), 0.0], [perr, phase(perr), 0.0, 0.0]);
        let (a, x) = (g("fields"), g("fields_x"));
        put2("fields", [a, (x * 4.0).trunc().min(3.0), perr, phase(perr)], Z);
        let (a, x, y) = (g("composite"), p.gd("composite_x", 0.3), p.gd("composite_y", 0.5));
        put2("composite", [a, 2.0 + rnd(x * 6.0), y * 2.0, 0.0], Z);
        let (a, x) = (g("palette"), g("palette_x"));
        put2("palette", [a, (x * 4.0).trunc().min(3.0), ((frame * 2) % 256) as f64, 0.0], Z);

        // ---- WAVEFOLD: folded into the decode table for 8-bit codecs, done in the shader for 16-bit
        let a = g("drive");
        let gdr = 1.0 + 11.0 * a * a.sqrt();
        let bias = (g("drive_x") - 0.5) * 1.5 * a;
        put2("drive", [a, gdr, bias, 0.0], Z);
        let mut decode = vec![0f32; 256];
        if lay.sb == 1 {
            let (dec, _) = META.tables(&p.enc).expect("8-bit codec table");
            for (i, v) in decode.iter_mut().enumerate() {
                let mut y = f32::from_le_bytes(dec[i * 4..i * 4 + 4].try_into().unwrap()) as f64;
                if a > 0.0 {
                    y = (y + bias) * gdr - 1.0;
                    y -= 4.0 * (y / 4.0).floor();
                    y = (y - 2.0).abs() - 1.0;
                }
                *v = y as f32;
            }
        }
        Derived { lay, fx, active, read_side, byte_side, edits, show_side, dram, taps, hsync_rows, loop_span: span, decode }
    }
}

/// Sparse random taps with an exponential decay (see `reverb_taps` in effects.py).
pub fn reverb_taps(x: f64, l: f64) -> Vec<[f32; 2]> {
    let n = META.c.TAPS;
    let mut r = PyRandom::new(1234);
    let span = exp_lerp(l / 6.0, l * 60.0, x);
    let mut taps = vec![[0f32; 2]; n];
    for (k, t) in taps.iter_mut().enumerate() {
        let d = span * ((k as f64 + r.random()) / n as f64).powf(1.6) + 1.0;
        let sign = if r.random() < 0.8 { 1.0 } else { -1.0 };
        *t = [rnd(d) as f32, (sign * (-2.0 * d / span).exp()) as f32];
    }
    // numpy's float32 pairwise sum: eight running totals, combined in pairs
    let mut acc = [0f32; 8];
    for (i, t) in taps.iter().enumerate() {
        acc[i % 8] += t[1].abs();
    }
    let sum = ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]));
    let scale = 1.0f32 / sum;
    for t in taps.iter_mut() {
        t[1] *= scale;
    }
    taps
}
