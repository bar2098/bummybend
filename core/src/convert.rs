//! Turn whatever a camera, capture card or video decoder delivers into what the engine bends: the frame at
//! the bend resolution, as RGBA pixels, or (in YUV mode) as packed YUYV 4:2:2 bytes.
//!
//! The picture is fitted inside the bend frame without stretching (black bars), sampled nearest-neighbour.
//! Capture cards send YUYV; phone cameras and decoders send planar / semi-planar 4:2:0. When the bend format
//! is YUV and the source is YUV, the luma and chroma bytes go through as they are.

/// One plane of a planar picture.
pub struct Plane<'a> {
    pub data: &'a [u8],
    /// bytes from the start of one row to the next
    pub row_stride: usize,
    /// bytes from one sample to the next (2 for the interleaved chroma of NV12 / NV21)
    pub pixel_stride: usize,
}

/// What to produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub w: u32,
    pub h: u32,
    pub yuv: bool,
}

impl Target {
    pub fn bytes(&self) -> usize {
        (self.w * self.h * if self.yuv { 2 } else { 4 }) as usize
    }
}

/// For each destination column / row: the source column / row, or usize::MAX in the black bars.
fn fit(sw: usize, sh: usize, dw: usize, dh: usize) -> (Vec<usize>, Vec<usize>) {
    if sw == 0 || sh == 0 {
        return (vec![usize::MAX; dw], vec![usize::MAX; dh]);
    }
    // the largest size with the source's shape that fits in the destination
    let (fw, fh) = if sw * dh >= sh * dw { (dw, (sh * dw / sw).max(1)) } else { ((sw * dh / sh).max(1), dh) };
    let (ox, oy) = ((dw - fw) / 2, (dh - fh) / 2);
    let map = |n: usize, o: usize, f: usize, s: usize| -> Vec<usize> {
        (0..n).map(|d| if d < o || d >= o + f { usize::MAX } else { ((d - o) * s / f).min(s - 1) }).collect()
    };
    (map(dw, ox, fw, sw), map(dh, oy, fh, sh))
}

/// Video-range BT.601, the matrix capture cards and phone cameras use for SD/HD video bytes.
#[inline]
fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = (y as i32 - 16) * 298;
    let (d, e) = (u as i32 - 128, v as i32 - 128);
    let clamp = |x: i32| ((x + 128) >> 8).clamp(0, 255) as u8;
    [clamp(c + 409 * e), clamp(c - 100 * d - 208 * e), clamp(c + 516 * d)]
}

#[inline]
fn rgb_to_yuv(r: u8, g: u8, b: u8) -> [u8; 3] {
    let (r, g, b) = (r as i32, g as i32, b as i32);
    [(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8,
     (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8,
     (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8]
}

/// Run `f(row index, row bytes)` over every row of `out`, split across up to four threads: a 1080p frame is
/// two million pixels, sixty times a second, and phones have the cores to spare.
fn par_rows(out: &mut [u8], row_bytes: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    let rows = out.len() / row_bytes.max(1);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
    if threads <= 1 || rows < 64 {
        for (y, row) in out.chunks_exact_mut(row_bytes).enumerate() {
            f(y, row);
        }
        return;
    }
    let per = rows.div_ceil(threads);
    std::thread::scope(|s| {
        for (t, chunk) in out.chunks_mut(per * row_bytes).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (i, row) in chunk.chunks_exact_mut(row_bytes).enumerate() {
                    f(t * per + i, row);
                }
            });
        }
    });
}

/// Fill `out` from a per-pixel source of (Y, U, V).
fn from_yuv(t: Target, sw: usize, sh: usize, sample: impl Fn(usize, usize) -> [u8; 3] + Sync) -> Vec<u8> {
    let (dw, dh) = (t.w as usize, t.h as usize);
    let (xs, ys) = fit(sw, sh, dw, dh);
    let mut out = vec![0u8; t.bytes()];
    if t.yuv {
        par_rows(&mut out, dw * 2, |dy, row| {
            // black in YUYV is Y=16, U=V=128
            for px in row.chunks_exact_mut(2) {
                px[0] = 16;
                px[1] = 128;
            }
            let sy = ys[dy];
            if sy == usize::MAX {
                return;
            }
            for dx in (0..dw - 1).step_by(2) {
                let (x0, x1) = (xs[dx], xs[dx + 1]);
                if x0 == usize::MAX || x1 == usize::MAX {
                    continue;
                }
                let (a, b) = (sample(x0, sy), sample(x1, sy));
                row[dx * 2..dx * 2 + 4].copy_from_slice(&[a[0], a[1], b[0], a[2]]);
            }
        });
    } else {
        par_rows(&mut out, dw * 4, |dy, row| {
            for px in row.chunks_exact_mut(4) {
                px[3] = 255;
            }
            let sy = ys[dy];
            if sy == usize::MAX {
                return;
            }
            for (dx, &sx) in xs.iter().enumerate().filter(|(_, sx)| **sx != usize::MAX) {
                let [y, u, v] = sample(sx, sy);
                row[dx * 4..dx * 4 + 3].copy_from_slice(&yuv_to_rgb(y, u, v));
            }
        });
    }
    out
}

/// Planar or semi-planar 4:2:0 (Android YUV_420_888, NV12, NV21, I420): chroma is half size both ways.
pub fn yuv420(t: Target, w: u32, h: u32, y: Plane, u: Plane, v: Plane) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let ok = |p: &Plane, pw: usize, ph: usize| pw == 0 || ph == 0 || p.data.len() > (ph - 1) * p.row_stride + (pw - 1) * p.pixel_stride;
    if !ok(&y, w, h) || !ok(&u, w / 2, h / 2) || !ok(&v, w / 2, h / 2) {
        return vec![0; t.bytes()]; // a short buffer: black rather than a crash
    }
    from_yuv(t, w, h, |x, yy| {
        let c = (yy / 2) * u.row_stride + (x / 2) * u.pixel_stride;
        let cv = (yy / 2) * v.row_stride + (x / 2) * v.pixel_stride;
        [y.data[yy * y.row_stride + x * y.pixel_stride], u.data[c], v.data[cv]]
    })
}

/// Packed YUYV 4:2:2, what a USB capture card sends uncompressed.
pub fn yuyv(t: Target, w: u32, h: u32, data: &[u8], row_stride: usize) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    if w < 2 || h == 0 || data.len() < (h - 1) * row_stride + w * 2 {
        return vec![0; t.bytes()];
    }
    if (t.w as usize, t.h as usize) == (w, h) && w % 2 == 0 {
        // the usual case, a card sending exactly the bend resolution: no fitting, straight loops
        let mut out = vec![0u8; t.bytes()];
        if t.yuv {
            // YUV in, YUV out: the card's bytes, untouched
            par_rows(&mut out, w * 2, |y, row| row.copy_from_slice(&data[y * row_stride..y * row_stride + w * 2]));
        } else {
            par_rows(&mut out, w * 4, |y, row| {
                let src = &data[y * row_stride..y * row_stride + w * 2];
                for (px, yuyv) in row.chunks_exact_mut(8).zip(src.chunks_exact(4)) {
                    let (a, b) = (yuv_to_rgb(yuyv[0], yuyv[1], yuyv[3]), yuv_to_rgb(yuyv[2], yuyv[1], yuyv[3]));
                    px.copy_from_slice(&[a[0], a[1], a[2], 255, b[0], b[1], b[2], 255]);
                }
            });
        }
        return out;
    }
    from_yuv(t, w, h, |x, y| {
        let p = y * row_stride + (x & !1) * 2;
        [data[y * row_stride + x * 2], data[p + 1], data[p + 3]]
    })
}

/// 8-bit RGBA or BGRA (iOS cameras and players deliver BGRA).
pub fn rgba(t: Target, w: u32, h: u32, data: &[u8], row_stride: usize, bgra: bool) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || data.len() < (h - 1) * row_stride + w * 4 {
        return vec![0; t.bytes()];
    }
    let (r, b) = if bgra { (2, 0) } else { (0, 2) };
    if t.yuv {
        return from_yuv(t, w, h, |x, y| {
            let p = y * row_stride + x * 4;
            rgb_to_yuv(data[p + r], data[p + 1], data[p + b])
        });
    }
    let (dw, dh) = (t.w as usize, t.h as usize);
    let (xs, ys) = fit(w, h, dw, dh);
    let mut out = vec![0u8; t.bytes()];
    for px in out.chunks_exact_mut(4) {
        px[3] = 255;
    }
    for (dy, &sy) in ys.iter().enumerate().filter(|(_, sy)| **sy != usize::MAX) {
        let row = &mut out[dy * dw * 4..(dy + 1) * dw * 4];
        for (dx, &sx) in xs.iter().enumerate().filter(|(_, sx)| **sx != usize::MAX) {
            let p = sy * row_stride + sx * 4;
            row[dx * 4..dx * 4 + 3].copy_from_slice(&[data[p + r], data[p + 1], data[p + b]]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGB: Target = Target { w: 64, h: 36, yuv: false };
    const YUV: Target = Target { w: 64, h: 36, yuv: true };

    #[test]
    fn same_size_fast_path_matches_the_general_one() {
        let (w, h) = (128usize, 72usize); // tall enough to be split across threads
        let src: Vec<u8> = (0..w * h * 2).map(|i| (i * 31 % 253) as u8).collect();
        let t = Target { w: w as u32, h: h as u32, yuv: false };
        let fast = yuyv(t, w as u32, h as u32, &src, w * 2);
        let general = from_yuv(t, w, h, |x, y| {
            let p = y * w * 2 + (x & !1) * 2;
            [src[y * w * 2 + x * 2], src[p + 1], src[p + 3]]
        });
        assert_eq!(fast, general);
        // and with padded rows (a stride wider than the picture)
        let stride = w * 2 + 16;
        let padded: Vec<u8> = (0..h).flat_map(|y| src[y * w * 2..(y + 1) * w * 2].iter().copied().chain([0u8; 16])).collect();
        assert_eq!(yuyv(t, w as u32, h as u32, &padded, stride), fast);
    }

    #[test]
    fn fits_without_stretching() {
        // a 4:3 source in a 16:9 frame: bars left and right, all rows used
        let (xs, ys) = fit(40, 30, 64, 36);
        assert_eq!(xs.iter().filter(|x| **x == usize::MAX).count(), 16);
        assert_eq!((xs[8], xs[55], xs[7], xs[56]), (0, 39, usize::MAX, usize::MAX));
        assert!(ys.iter().all(|y| *y != usize::MAX) && ys[0] == 0 && ys[35] == 29);
        // a wide source: bars top and bottom
        let (xs, ys) = fit(128, 36, 64, 36);
        assert!(xs.iter().all(|x| *x != usize::MAX));
        assert_eq!(ys.iter().filter(|y| **y == usize::MAX).count(), 18);
    }

    #[test]
    fn colours_survive_a_round_trip() {
        for c in [[255u8, 255, 255], [0, 0, 0], [200, 30, 40], [20, 180, 60], [30, 40, 220], [128, 128, 128]] {
            let [y, u, v] = rgb_to_yuv(c[0], c[1], c[2]);
            let back = yuv_to_rgb(y, u, v);
            for k in 0..3 {
                assert!((back[k] as i32 - c[k] as i32).abs() <= 4, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn yuyv_passes_straight_through_in_yuv_mode() {
        // same size, YUV in, YUV out: the card's bytes must arrive untouched
        let src: Vec<u8> = (0..64 * 36 * 2).map(|i| (i * 7 % 251) as u8).collect();
        assert_eq!(yuyv(YUV, 64, 36, &src, 64 * 2), src);
    }

    #[test]
    fn every_format_gives_the_same_picture() {
        // a red left half and a blue right half, delivered four ways
        let (w, h) = (64usize, 36usize);
        let colour = |x: usize| if x < w / 2 { [220u8, 20, 20] } else { [20u8, 20, 220] };
        let rgba_src: Vec<u8> = (0..w * h).flat_map(|i| { let c = colour(i % w); [c[0], c[1], c[2], 255] }).collect();
        let bgra_src: Vec<u8> = rgba_src.chunks(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        let yuv: Vec<[u8; 3]> = (0..w * h).map(|i| { let c = colour(i % w); rgb_to_yuv(c[0], c[1], c[2]) }).collect();
        let yuyv_src: Vec<u8> = (0..w * h / 2).flat_map(|i| [yuv[i * 2][0], yuv[i * 2][1], yuv[i * 2 + 1][0], yuv[i * 2][2]]).collect();
        let y_plane: Vec<u8> = yuv.iter().map(|p| p[0]).collect();
        let nv12: Vec<u8> = (0..h / 2).flat_map(|r| (0..w / 2).flat_map(move |c| (r * 2 * w + c * 2, ()).0..=(r * 2 * w + c * 2))).flat_map(|i| [yuv[i][1], yuv[i][2]]).collect();
        let a = rgba(RGB, 64, 36, &rgba_src, w * 4, false);
        let b = rgba(RGB, 64, 36, &bgra_src, w * 4, true);
        let c = yuyv(RGB, 64, 36, &yuyv_src, w * 2);
        let d = yuv420(RGB, 64, 36, Plane { data: &y_plane, row_stride: w, pixel_stride: 1 },
                       Plane { data: &nv12, row_stride: w, pixel_stride: 2 }, Plane { data: &nv12[1..], row_stride: w, pixel_stride: 2 });
        assert_eq!(a, rgba_src);
        assert_eq!(b, rgba_src);
        for other in [&c, &d] {
            let worst = other.iter().zip(&a).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            assert!(worst <= 5, "off by {worst}");
        }
        // and a short buffer never panics
        assert_eq!(yuyv(RGB, 64, 36, &yuyv_src[..100], w * 2).len(), RGB.bytes());
        assert_eq!(rgba(YUV, 64, 36, &rgba_src[..100], w * 4, false).len(), YUV.bytes());
    }
}
