//! The H.264 effects where there is no ffmpeg (phones), done in-process with OpenH264: frames are encoded, the
//! stream is edited (crate::mosh), and a decoder decodes what is left. Its error concealment is switched on, so
//! with a keyframe gone it does not wait for the next one: it keeps applying motion frames to the old picture.
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

use openh264::decoder::{Decoder, DecoderConfig};
use openh264::encoder::{Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode};
use openh264::formats::YUVSlices;
use openh264::OpenH264API;
use openh264_sys2::{SBufferInfo, DECODER_OPTION_ERROR_CON_IDC, ERROR_CON_SLICE_COPY};

use crate::app::FrameStage;
use crate::convert::{self, Plane, Target};
use crate::jpeg::par;
use crate::mosh::{Knobs, Mosh};

/// The frame (RGBA, or packed YUYV) as planar 4:2:0 video-range BT.601, the encoder's input.
fn to_i420(frame: &[u8], w: usize, yuv: bool, y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    let bpp = if yuv { 2 } else { 4 };
    let mut rows: Vec<(&[u8], &mut [u8], &mut [u8], &mut [u8])> = frame
        .chunks_exact(2 * w * bpp)
        .zip(y.chunks_exact_mut(2 * w))
        .zip(u.chunks_exact_mut(w / 2))
        .zip(v.chunks_exact_mut(w / 2))
        .map(|(((s, y), u), v)| (s, y, u, v))
        .collect();
    par(&mut rows, |(src, y, u, v)| {
        let (s0, s1) = src.split_at(w * bpp);
        let (y0, y1) = y.split_at_mut(w);
        if yuv {
            for x in 0..w / 2 {
                let (a, b) = (&s0[4 * x..4 * x + 4], &s1[4 * x..4 * x + 4]);
                (y0[2 * x], y0[2 * x + 1], y1[2 * x], y1[2 * x + 1]) = (a[0], a[2], b[0], b[2]);
                u[x] = ((a[1] as u16 + b[1] as u16 + 1) / 2) as u8;
                v[x] = ((a[3] as u16 + b[3] as u16 + 1) / 2) as u8;
            }
        } else {
            let luma = |p: &[u8]| (((66 * p[0] as i32 + 129 * p[1] as i32 + 25 * p[2] as i32 + 128) >> 8) + 16) as u8;
            for x in 0..w / 2 {
                let (a, b, c, d) = (&s0[8 * x..8 * x + 4], &s0[8 * x + 4..8 * x + 8], &s1[8 * x..8 * x + 4], &s1[8 * x + 4..8 * x + 8]);
                (y0[2 * x], y0[2 * x + 1], y1[2 * x], y1[2 * x + 1]) = (luma(a), luma(b), luma(c), luma(d));
                let sum = |i: usize| (a[i] as i32 + b[i] as i32 + c[i] as i32 + d[i] as i32 + 2) / 4;
                let (r, g, bl) = (sum(0), sum(1), sum(2));
                u[x] = (((-38 * r - 74 * g + 112 * bl + 128) >> 8) + 128) as u8;
                v[x] = (((112 * r - 94 * g - 18 * bl + 128) >> 8) + 128) as u8;
            }
        }
    });
}

/// Encoder, edit and decoder for one frame size.
pub struct Codec {
    target: Target,
    enc: Encoder,
    dec: Decoder,
    mosh: Mosh,
    planes: (Vec<u8>, Vec<u8>, Vec<u8>),
}

impl Codec {
    /// `gap`: frames from one keyframe to the next.
    pub fn new(w: u32, h: u32, yuv: bool, gap: i64) -> Result<Self, String> {
        if w % 2 != 0 || h % 2 != 0 {
            return Err(format!("{w}x{h}: H.264 needs even sizes"));
        }
        let config = EncoderConfig::new()
            .intra_frame_period(IntraFramePeriod::from_num_frames(gap.max(1) as u32))
            // a constant quantiser, like the constant-quality setting ffmpeg's encoder runs with on desktop
            .rate_control_mode(RateControlMode::Off)
            .max_frame_rate(FrameRate::from_hz(60.0))
            .complexity(Complexity::Low)
            .scene_change_detect(false)
            .skip_frames(false);
        let enc = Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|e| format!("H.264 encoder: {e}"))?;
        let mut dec = Decoder::with_api_config(OpenH264API::from_source(), DecoderConfig::new()).map_err(|e| format!("H.264 decoder: {e}"))?;
        // With concealment off the decoder shows nothing after a missing keyframe until the next one arrives.
        let mut conceal = ERROR_CON_SLICE_COPY;
        // SAFETY: the option takes a pointer to an int, read during the call.
        unsafe { dec.raw_api().set_option(DECODER_OPTION_ERROR_CON_IDC, (&mut conceal as *mut i32).cast()) };
        let (w, h) = (w as usize, h as usize);
        Ok(Codec { target: Target { w: w as u32, h: h as u32, yuv }, enc, dec, mosh: Mosh::default(), planes: (vec![0; w * h], vec![0; w * h / 4], vec![0; w * h / 4]) })
    }

    /// One frame through the encoder, the edit and the decoder. Returns the decoder's newest picture, if it made one
    /// (none when a keyframe was thrown away).
    pub fn step(&mut self, frame: &[u8], knobs: Knobs) -> Option<Vec<u8>> {
        let (w, h) = (self.target.w as usize, self.target.h as usize);
        if frame.len() != self.target.bytes() {
            return None;
        }
        to_i420(frame, w, self.target.yuv, &mut self.planes.0, &mut self.planes.1, &mut self.planes.2);
        let source = YUVSlices::new((&self.planes.0, &self.planes.1, &self.planes.2), (w, h), (w, w / 2, w / 2));
        let (kind, unit) = {
            let stream = self.enc.encode(&source).ok()?;
            (stream.frame_type(), stream.to_vec())
        };
        if unit.is_empty() {
            return None;
        }
        let copies = self.mosh.copies(kind == FrameType::IDR, kind == FrameType::P, knobs);
        let mut picture = None;
        for _ in 0..copies {
            let mut planes = [std::ptr::null_mut::<u8>(); 3];
            let mut info = SBufferInfo::default();
            // SAFETY: `unit` outlives the call; the decoder fills `planes` with pointers into its own picture
            // buffer, valid until the next decode call. Its return state is not checked: "a reference is
            // missing" is exactly what this effect causes, and the picture is still produced.
            unsafe { self.dec.raw_api().decode_frame_no_delay(unit.as_ptr(), unit.len() as i32, planes.as_mut_ptr(), &mut info) };
            if info.iBufferStatus == 1 && planes.iter().all(|p| !p.is_null()) {
                picture = Some((planes, info));
            }
        }
        let (planes, info) = picture?;
        // SAFETY: a system-memory buffer is what the decoder reports for a finished picture; sizes and strides are its own.
        let b = unsafe { info.UsrData.sSystemBuffer };
        let (pw, ph, sy, sc) = (b.iWidth as usize, b.iHeight as usize, b.iStride[0] as usize, b.iStride[1] as usize);
        if pw == 0 || ph == 0 || sy < pw || sc < pw / 2 {
            return None;
        }
        // SAFETY: the planes are `stride * rows` bytes, luma `ph` rows and chroma half that (rounded up).
        let (y, u, v) = unsafe {
            (std::slice::from_raw_parts(planes[0], sy * ph), std::slice::from_raw_parts(planes[1], sc * ph.div_ceil(2)), std::slice::from_raw_parts(planes[2], sc * ph.div_ceil(2)))
        };
        let plane = |data, row_stride| Plane { data, row_stride, pixel_stride: 1 };
        Some(convert::yuv420(self.target, pw as u32, ph as u32, plane(y, sy), plane(u, sc), plane(v, sc)))
    }
}

/// Milliseconds for one frame through encoder and decoder at this size (a moving test picture, nothing dropped).
pub fn bench(w: u32, h: u32, yuv: bool, n: u32) -> Result<f64, String> {
    let frames = crate::selftest::test_frames(w, h, 8);
    let frames: Vec<Vec<u8>> = if yuv { frames.iter().map(|f| f.chunks_exact(4).flat_map(|p| [p[1], p[0]]).collect()).collect() } else { frames };
    let mut codec = Codec::new(w, h, yuv, 60)?;
    let t = std::time::Instant::now();
    for k in 0..n as usize {
        std::hint::black_box(codec.step(&frames[k % frames.len()], Knobs::default()));
    }
    Ok(t.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64)
}

/// The stage: frames in, moshed frames out, on its own thread.
pub struct Stage {
    input: SyncSender<Vec<u8>>,
    frame: Arc<Mutex<Option<Vec<u8>>>>,
    knobs: Arc<Mutex<Knobs>>,
}

impl Stage {
    pub fn start(w: u32, h: u32, yuv: bool, gap: i64) -> Self {
        let (input, rx) = sync_channel::<Vec<u8>>(1);
        let frame = Arc::new(Mutex::new(None));
        let knobs = Arc::new(Mutex::new(Knobs::default()));
        let (f2, k2) = (frame.clone(), knobs.clone());
        let work = move || {
            let mut codec = match Codec::new(w, h, yuv, gap) {
                Ok(c) => Some(c),
                Err(e) => {
                    log::error!("{e}");
                    None
                }
            };
            let (mut n, mut spent) = (0u32, std::time::Duration::ZERO);
            while let Ok(f) = rx.recv() {
                let t = std::time::Instant::now();
                let k = *k2.lock().unwrap_or_else(|p| p.into_inner());
                // without a codec the picture passes through untouched
                let out = match &mut codec {
                    Some(c) => c.step(&f, k),
                    None => Some(f),
                };
                if let Some(out) = out {
                    *f2.lock().unwrap_or_else(|p| p.into_inner()) = Some(out);
                }
                (n, spent) = (n + 1, spent + t.elapsed());
                if n == 240 {
                    log::info!("[h264] {:.1} ms a frame at {w}x{h} (encode, edit, decode)", spent.as_secs_f64() * 1000.0 / n as f64);
                    (n, spent) = (0, std::time::Duration::ZERO);
                }
            }
        };
        let _ = std::thread::Builder::new().name("bummybend-h264".into()).spawn(work);
        Stage { input, frame, knobs }
    }
    pub fn set(&self, k: Knobs) {
        *self.knobs.lock().unwrap_or_else(|p| p.into_inner()) = k;
    }
}

impl FrameStage for Stage {
    fn push(&self, frame: Vec<u8>) {
        let _ = self.input.try_send(frame);
    }
    fn latest(&self) -> Option<Vec<u8>> {
        self.frame.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(a: &[u8], b: &[u8]) -> f64 {
        a.iter().zip(b).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.len() as f64
    }

    /// A picture that moves sideways a little every frame.
    fn moving(w: usize, h: usize, k: usize, yuv: bool) -> Vec<u8> {
        let mut f = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let xs = x + 3 * k;
                let a = (((xs / 24 + y / 24) % 2) * 150 + 50) as u8;
                let b = ((xs * 3 + y) % 256) as u8 / 2 + 60;
                if yuv {
                    f.extend_from_slice(&[a.clamp(16, 235), if x % 2 == 0 { 110 } else { 150 }]);
                } else {
                    f.extend_from_slice(&[a, b, 255 - a, 255]);
                }
            }
        }
        f
    }

    #[test]
    fn untouched_stream_decodes_to_the_picture() {
        for yuv in [false, true] {
            let (w, h) = (320usize, 240usize);
            let mut c = Codec::new(w as u32, h as u32, yuv, 30).unwrap();
            let mut worst = 0f64;
            for k in 0..40 {
                let f = moving(w, h, k, yuv);
                let out = c.step(&f, Knobs::default()).expect("a picture for every frame");
                assert_eq!(out.len(), f.len());
                if k > 2 {
                    worst = worst.max(diff(&out, &f));
                }
            }
            assert!(worst < 14.0, "yuv={yuv}: decoded pictures differ from the input by {worst}");
        }
    }

    #[test]
    fn a_dropped_keyframe_leaves_motion_on_the_old_picture() {
        let (w, h) = (320usize, 240usize);
        let mut c = Codec::new(w as u32, h as u32, false, 10).unwrap();
        let drop = Knobs { drop: 1.0, rep: 0.0, rep_x: 0.0 };
        let (mut pictures, mut last, mut before) = (0, Vec::new(), Vec::new());
        for k in 0..45 {
            let f = moving(w, h, k, false);
            match c.step(&f, drop) {
                Some(out) => {
                    pictures += 1;
                    last = out;
                }
                None => assert!(k > 0 && k % 10 == 0, "only thrown-away keyframes give no picture (frame {k})"),
            }
            if k == 9 {
                before = last.clone();
            }
        }
        assert_eq!(pictures, 45 - 4, "every motion frame still decodes after its keyframe is gone");
        // the decoder did not freeze on the last good picture: motion kept being applied to it
        assert!(diff(&last, &before) > 3.0, "the picture kept changing: {}", diff(&last, &before));
    }

    #[test]
    fn repeated_motion_frames_are_decoded_again() {
        let (w, h) = (320usize, 240usize);
        let rep = Knobs { drop: 0.0, rep: 1.0, rep_x: 1.0 };
        let (mut plain, mut moshed) = (Codec::new(w as u32, h as u32, false, 300).unwrap(), Codec::new(w as u32, h as u32, false, 300).unwrap());
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for k in 0..12 {
            let f = moving(w, h, k, false);
            a = plain.step(&f, Knobs::default()).unwrap();
            b = moshed.step(&f, rep).unwrap();
        }
        assert!(diff(&a, &b) > 2.0, "eight copies of each motion frame change the picture: {}", diff(&a, &b));
    }
}
