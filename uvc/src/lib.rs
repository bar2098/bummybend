//! USB capture cards and webcams (USB Video Class) read straight from the USB device: pick a mode, negotiate,
//! and collect the video payloads into frames. No camera driver in between.
//!
//! Android needs this (most Android devices do not expose USB video as a camera): Java asks the user for
//! permission, opens the device and hands its file descriptor to `Uvc::start_fd`. On a desktop,
//! `Uvc::start_first` opens the first video device (the `uvc-probe` tool uses it to test a capture card).
//!
//! Uncompressed YUYV is used when the link can carry it at full frame rate (USB 3), else MJPEG.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::Arc;
use std::time::Duration;

use rusb::ffi;
use rusb::{Direction, TransferType, UsbContext};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub format: u8,
    pub frame: u8,
    pub w: u32,
    pub h: u32,
    /// frame interval in 100 ns units
    pub interval: u32,
    pub mjpeg: bool,
}

impl Mode {
    pub fn fps(&self) -> u32 {
        (10_000_000 / self.interval.max(1) + if 10_000_000 % self.interval.max(1) * 2 >= self.interval.max(1) { 1 } else { 0 }).max(1)
    }
    pub fn describe(&self) -> String {
        format!("{} {}x{}@{}", if self.mjpeg { "mjpeg" } else { "yuyv422" }, self.w, self.h, self.fps())
    }
}

/// Every YUYV and MJPEG mode in a VideoStreaming interface's class-specific descriptors.
pub fn parse_modes(extra: &[u8]) -> Vec<Mode> {
    let (mut out, mut i) = (Vec::new(), 0);
    let mut cur: Option<(u8, bool)> = None; // (format index, mjpeg) of the format the next frames belong to
    while i + 2 < extra.len() {
        let len = extra[i] as usize;
        if len < 3 || i + len > extra.len() {
            break;
        }
        let d = &extra[i..i + len];
        if d[1] == 0x24 {
            match d[2] {
                0x04 if len >= 21 => cur = (&d[5..9] == b"YUY2").then_some((d[3], false)), // uncompressed: only YUY2
                0x06 if len >= 4 => cur = Some((d[3], true)),
                0x10 => cur = None, // frame-based (H.264...): not used
                0x05 | 0x07 if len >= 26 => {
                    if let Some((format, mjpeg)) = cur {
                        let u16at = |o: usize| u16::from_le_bytes([d[o], d[o + 1]]) as u32;
                        let u32at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
                        let mut intervals = vec![u32at(21)];
                        let n = d[25] as usize;
                        if n == 0 && len >= 38 {
                            intervals.push(u32at(26)); // continuous: the shortest interval it supports
                        }
                        intervals.extend((0..n).filter(|k| 30 + k * 4 <= len).map(|k| u32at(26 + k * 4)));
                        for iv in intervals.into_iter().filter(|v| *v > 0) {
                            let m = Mode { format, frame: d[3], w: u16at(5), h: u16at(7), interval: iv, mjpeg };
                            if !out.contains(&m) {
                                out.push(m);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        i += len;
    }
    out
}

/// The mode that gives the most real frames at (or just above) the bend resolution; uncompressed wins a tie.
pub fn best_mode(modes: &[Mode], want_w: u32, want_h: u32) -> Option<Mode> {
    modes.iter().copied().max_by_key(|m| {
        let covers = m.w >= want_w && m.h >= want_h;
        let area = (m.w * m.h) as i64;
        (m.fps().min(60), covers, if covers { -area } else { area }, !m.mjpeg)
    })
}

/// Puts UVC payloads back together into frames.
pub struct Assembler {
    buf: Vec<u8>,
    fid: Option<u8>,
    bad: bool,
    mode: Mode,
    out: SyncSender<Vec<u8>>,
    pub frames: AtomicUsize,
}

impl Assembler {
    pub fn new(mode: Mode, out: SyncSender<Vec<u8>>) -> Self {
        Assembler { buf: Vec::with_capacity((mode.w * mode.h * 2) as usize), fid: None, bad: false, mode, out, frames: AtomicUsize::new(0) }
    }

    /// One payload: a header (length, flags, optional timestamps) followed by picture bytes.
    pub fn payload(&mut self, p: &[u8]) {
        if p.len() < 2 {
            return;
        }
        let hlen = p[0] as usize;
        if hlen < 2 || hlen > p.len() {
            return;
        }
        let info = p[1];
        let fid = info & 1;
        if self.fid.is_some_and(|f| f != fid) && !self.buf.is_empty() {
            self.finish(); // the frame id flipped without an end-of-frame mark
        }
        self.fid = Some(fid);
        if info & 0x40 != 0 {
            self.bad = true; // the device reports an error in this frame
        }
        // No real frame is longer than this (uncompressed 4:2:2 is two bytes a pixel, and a JPEG is smaller): a
        // device that keeps sending without ever ending the frame has what it sent thrown away, not kept.
        let most = (self.mode.w * self.mode.h * 4) as usize;
        if self.buf.len() + (p.len() - hlen) > most {
            self.buf.clear();
            self.bad = true;
        } else {
            self.buf.extend_from_slice(&p[hlen..]);
        }
        if info & 0x02 != 0 {
            self.finish();
        }
    }

    fn finish(&mut self) {
        let frame = std::mem::replace(&mut self.buf, Vec::with_capacity((self.mode.w * self.mode.h * 2) as usize));
        let bad = std::mem::take(&mut self.bad);
        let whole = if self.mode.mjpeg { frame.starts_with(&[0xFF, 0xD8]) } else { frame.len() >= (self.mode.w * self.mode.h * 2) as usize };
        if whole && !bad {
            self.frames.fetch_add(1, Ordering::Relaxed);
            let _ = self.out.try_send(frame); // the converter is busy: drop this frame rather than stall USB
        }
    }
}

struct Stream {
    asm: Assembler,
    stop: Arc<AtomicBool>,
    active: AtomicUsize,
    /// a transfer never reported back: its memory (and this struct, which its callback uses) must not be freed
    leaked: bool,
}

extern "system" fn on_transfer(t: *mut ffi::libusb_transfer) {
    unsafe {
        let s = &mut *((*t).user_data as *mut Stream);
        if (*t).status == ffi::constants::LIBUSB_TRANSFER_COMPLETED {
            for k in 0..(*t).num_iso_packets {
                let d = &*(*t).iso_packet_desc.as_ptr().add(k as usize);
                if d.status == ffi::constants::LIBUSB_TRANSFER_COMPLETED && d.actual_length > 0 {
                    let p = ffi::libusb_get_iso_packet_buffer_simple(t, k as u32);
                    s.asm.payload(std::slice::from_raw_parts(p, d.actual_length as usize));
                }
            }
        }
        let gone = matches!((*t).status, ffi::constants::LIBUSB_TRANSFER_NO_DEVICE | ffi::constants::LIBUSB_TRANSFER_CANCELLED);
        if gone || s.stop.load(Ordering::Relaxed) || ffi::libusb_submit_transfer(t) != 0 {
            s.active.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// A running capture. Dropping it stops the stream.
pub struct Uvc {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub mode: Mode,
    modes: Vec<Mode>,
    /// "SuperSpeed, isochronous, 1024 bytes per interval": how the device is connected
    pub link: String,
}

impl Drop for Uvc {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Set UVC_DEBUG=1 to print what the device says while streaming starts.
fn debug(msg: impl FnOnce() -> String) {
    if std::env::var_os("UVC_DEBUG").is_some() {
        eprintln!("[uvc] {}", msg());
    }
}

fn err<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}

impl Uvc {
    /// `fd`: the open USB device from Android's UsbDeviceConnection. `frames`: finished frames (raw YUYV or
    /// one JPEG each) are sent here. `status`: one line when the stream ends by itself.
    #[cfg(unix)]
    pub fn start_fd(fd: i32, want_w: u32, want_h: u32, frames: SyncSender<Vec<u8>>, status: impl Fn(String) + Send + 'static) -> Result<Uvc, String> {
        let _ = rusb::disable_device_discovery(); // Android: apps may not scan the bus, only use the device they were given
        let ctx = rusb::Context::new().map_err(err("USB"))?;
        let handle = unsafe { ctx.open_device_with_fd(fd) }.map_err(err("opening the USB device"))?;
        // Java already claimed the video interfaces on this file descriptor (taking them from any system
        // driver), so there is nothing to detach: asking the kernel to would fail with "busy".
        Self::start(ctx, handle, false, want_w, want_h, frames, status)
    }

    /// Open the first USB video device on this machine (desktop; needs permission to use the USB device).
    pub fn start_first(want_w: u32, want_h: u32, frames: SyncSender<Vec<u8>>, status: impl Fn(String) + Send + 'static) -> Result<Uvc, String> {
        let ctx = rusb::Context::new().map_err(err("USB"))?;
        for dev in ctx.devices().map_err(err("listing USB devices"))?.iter() {
            let Ok(config) = dev.active_config_descriptor() else { continue };
            if config.interfaces().any(|i| i.descriptors().any(|d| d.class_code() == 0x0E && d.sub_class_code() == 2)) {
                let handle = dev.open().map_err(err("opening the USB video device"))?;
                return Self::start(ctx.clone(), handle, true, want_w, want_h, frames, status);
            }
        }
        Err("no USB video device found".into())
    }

    /// Every mode the device's VideoStreaming interface lists.
    pub fn modes(&self) -> &[Mode] {
        &self.modes
    }

    fn start(ctx: rusb::Context, handle: rusb::DeviceHandle<rusb::Context>, detach: bool, want_w: u32, want_h: u32, frames: SyncSender<Vec<u8>>,
             status: impl Fn(String) + Send + 'static) -> Result<Uvc, String> {
        let dev = handle.device();
        let config = dev.active_config_descriptor().map_err(err("reading the device"))?;

        // the VideoStreaming interface (class 14, subclass 2) and the UVC version from VideoControl (subclass 1)
        let (mut vs, mut uvc11, mut bcd) = (None, false, 0u16);
        for iface in config.interfaces() {
            for d in iface.descriptors() {
                if d.class_code() != 0x0E {
                    continue;
                }
                if d.sub_class_code() == 1 && d.extra().len() >= 5 && d.extra()[2] == 0x01 {
                    bcd = u16::from_le_bytes([d.extra()[3], d.extra()[4]]);
                    uvc11 = bcd >= 0x0110;
                }
                if d.sub_class_code() == 2 && vs.is_none() && d.setting_number() == 0 {
                    vs = Some(d.interface_number());
                }
            }
        }
        let vs = vs.ok_or("this USB device is not a video device")?;
        let iface = config.interfaces().find(|i| i.number() == vs).unwrap();
        let alt0 = iface.descriptors().find(|d| d.setting_number() == 0).unwrap();
        let modes = parse_modes(alt0.extra());
        let mode = best_mode(&modes, want_w, want_h).ok_or("the device offers no YUYV or MJPEG video")?;

        if detach {
            let _ = handle.set_auto_detach_kernel_driver(true); // desktop: push the system's video driver aside
        }
        handle.claim_interface(vs).map_err(err("claiming the video interface"))?;

        // UVC has no "stop" message for bulk devices: Windows and Linux clear the endpoint's halt state when a
        // stream ends, and devices take that as "stopped". Do it before negotiating too, so a stream left
        // running by a crash is stopped and host and device are back in step. (Never after: it would stop
        // the stream that was just started.)
        for d in iface.descriptors().filter(|d| d.setting_number() == 0) {
            for ep in d.endpoint_descriptors().filter(|e| e.direction() == Direction::In && e.transfer_type() == TransferType::Bulk) {
                let _ = handle.clear_halt(ep.address());
            }
        }

        // negotiate: propose (probe), read back what the device settled on, commit it
        let mut probe = vec![0u8; if uvc11 { 34 } else { 26 }];
        probe[0] = 1; // keep the frame interval fixed
        probe[2] = mode.format;
        probe[3] = mode.frame;
        probe[4..8].copy_from_slice(&mode.interval.to_le_bytes());
        let t = Duration::from_millis(1000);
        handle.write_control(0x21, 0x01, 0x0100, vs as u16, &probe, t).map_err(err("proposing a video mode"))?;
        let n = handle.read_control(0xA1, 0x81, 0x0100, vs as u16, &mut probe, t).map_err(err("reading the video mode back"))?;
        handle.write_control(0x21, 0x01, 0x0200, vs as u16, &probe[..n.max(26).min(probe.len())], t).map_err(err("starting the video mode"))?;
        let max_payload = u32::from_le_bytes([probe[22], probe[23], probe[24], probe[25]]) as usize;

        // the endpoint: isochronous on an alternate setting big enough for the payloads, or bulk on setting 0
        let superspeed = matches!(dev.speed(), rusb::Speed::Super | rusb::Speed::SuperPlus);
        let mut iso: Option<(u8, u8, usize)> = None; // (alt setting, endpoint, bytes per interval)
        let mut bulk: Option<u8> = None;
        for d in iface.descriptors() {
            for ep in d.endpoint_descriptors().filter(|e| e.direction() == Direction::In) {
                match ep.transfer_type() {
                    TransferType::Isochronous => {
                        let w = ep.max_packet_size() as usize;
                        let mut size = (w & 0x7FF) * (((w >> 11) & 3) + 1);
                        if let Some(x) = ep.extra().filter(|x| superspeed && x.len() >= 6 && x[1] == 0x30) {
                            size = u16::from_le_bytes([x[4], x[5]]) as usize; // SuperSpeed companion: bytes per interval
                        }
                        let better = match iso {
                            None => true,
                            Some((_, _, have)) => if have >= max_payload { size >= max_payload && size < have } else { size > have },
                        };
                        if size > 0 && better {
                            iso = Some((d.setting_number(), ep.address(), size));
                        }
                    }
                    TransferType::Bulk if d.setting_number() == 0 => bulk = Some(ep.address()),
                    _ => {}
                }
            }
        }
        if iso.is_none() && bulk.is_none() {
            return Err("the device has no video endpoint".into());
        }
        if let Some((alt, _, _)) = iso {
            handle.set_alternate_setting(vs, alt).map_err(err("not enough USB bandwidth for this video mode"))?;
        }

        debug(|| format!("UVC {bcd:#06x}, probe answered {n} bytes: {:02x?}", &probe[..n.min(probe.len())]));
        let link = format!("{:?} speed, {}", dev.speed(), match iso {
            Some((alt, _, size)) => format!("isochronous (setting {alt}, {size} bytes per interval), payloads up to {max_payload}"),
            None => format!("bulk, payloads up to {max_payload}"),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let thread = std::thread::Builder::new().name("bummybend-usb".into()).spawn(move || {
            let mut stream = Box::new(Stream { asm: Assembler::new(mode, frames), stop: stop2.clone(), active: AtomicUsize::new(0), leaked: false });
            let end = if let Some((_, ep, size)) = iso {
                unsafe { run_iso(&ctx, &handle, ep, size, &mut stream) }
            } else {
                run_bulk(&handle, bulk.unwrap(), if max_payload > 0 { max_payload } else { 16384 }, &mut stream)
            };
            let _ = handle.set_alternate_setting(vs, 0);
            let _ = handle.release_interface(vs);
            // on a desktop the system's own video driver was pushed aside: a device reset lets it come back
            #[cfg(not(target_os = "android"))]
            let _ = handle.reset();
            if stream.leaked {
                std::mem::forget(stream);
            }
            if !stop2.load(Ordering::Relaxed) {
                status(end);
            }
        }).map_err(err("starting the USB thread"))?;
        Ok(Uvc { stop, thread: Some(thread), mode, modes, link })
    }
}

unsafe fn run_iso(ctx: &rusb::Context, handle: &rusb::DeviceHandle<rusb::Context>, ep: u8, size: usize, stream: &mut Box<Stream>) -> String {
    const TRANSFERS: usize = 8;
    const PACKETS: i32 = 32;
    let mut transfers = Vec::new();
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    let user = &mut **stream as *mut Stream as *mut std::ffi::c_void;
    for _ in 0..TRANSFERS {
        let t = ffi::libusb_alloc_transfer(PACKETS);
        if t.is_null() {
            break;
        }
        let mut buf = vec![0u8; size * PACKETS as usize];
        ffi::libusb_fill_iso_transfer(t, handle.as_raw(), ep, buf.as_mut_ptr(), buf.len() as i32, PACKETS, on_transfer, user, 1000);
        ffi::libusb_set_iso_packet_lengths(t, size as u32);
        buffers.push(buf);
        if ffi::libusb_submit_transfer(t) == 0 {
            stream.active.fetch_add(1, Ordering::Relaxed);
        }
        transfers.push(t);
    }
    let mut end = String::from("the capture device stopped");
    if stream.active.load(Ordering::Relaxed) == 0 {
        end = "the capture device would not start streaming".into();
    }
    let (mut last_count, mut quiet) = (0, std::time::Instant::now());
    while stream.active.load(Ordering::Relaxed) > 0 {
        if ctx.handle_events(Some(Duration::from_millis(100))).is_err() {
            break;
        }
        let n = stream.asm.frames.load(Ordering::Relaxed);
        if n != last_count {
            last_count = n;
            quiet = std::time::Instant::now();
        } else if quiet.elapsed() > Duration::from_secs(3) && !stream.stop.load(Ordering::Relaxed) {
            end = "no picture from the capture device (is something plugged into its HDMI input?)".into();
            quiet = std::time::Instant::now();
        }
    }
    // every transfer must report back (its callback runs) before its memory goes away
    for t in &transfers {
        ffi::libusb_cancel_transfer(*t);
    }
    let until = std::time::Instant::now() + Duration::from_secs(3);
    while stream.active.load(Ordering::Relaxed) > 0 && std::time::Instant::now() < until {
        let _ = ctx.handle_events(Some(Duration::from_millis(50)));
    }
    if stream.active.load(Ordering::Relaxed) > 0 {
        // one never came back: leaking a few buffers is safe, freeing memory a late callback may touch is not
        stream.leaked = true;
        std::mem::forget(buffers);
        std::mem::forget(transfers);
    } else {
        for t in transfers {
            ffi::libusb_free_transfer(t);
        }
        drop(buffers);
    }
    end
}

fn run_bulk(handle: &rusb::DeviceHandle<rusb::Context>, ep: u8, max_payload: usize, stream: &mut Box<Stream>) -> String {
    // Each read must ask for exactly one payload (the negotiated size): a payload starts with its own header,
    // so a bigger read would swallow the start of the next one.
    let mut buf = vec![0u8; max_payload];
    let (mut timeouts, mut reads) = (0, 0);

    while !stream.stop.load(Ordering::Relaxed) {
        let r = handle.read_bulk(ep, &mut buf, Duration::from_millis(500));
        if reads < 6 {
            reads += 1;
            debug(|| format!("bulk read on {ep:#04x} (asked {}): {:?} head {:02x?}", buf.len(), r, &buf[..12]));
        }
        match r {
            Ok(n) => {
                timeouts = 0;
                stream.asm.payload(&buf[..n]);
            }
            Err(rusb::Error::Timeout) => {
                timeouts += 1;
                if timeouts > 10 {
                    return "no picture from the capture device (is something plugged into its HDMI input?)".into();
                }
            }
            Err(e) => {
                let _ = handle.clear_halt(ep);
                return format!("the capture device stopped: {e}");
            }
        }
    }
    let _ = handle.clear_halt(ep);
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame_desc(subtype: u8, index: u8, w: u16, h: u16, intervals: &[u32]) -> Vec<u8> {
        let mut d = vec![(26 + intervals.len() * 4) as u8, 0x24, subtype, index, 0];
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        d.extend([0u8; 12]);
        d.extend(intervals[0].to_le_bytes());
        d.push(intervals.len() as u8);
        for i in intervals {
            d.extend(i.to_le_bytes());
        }
        d
    }

    fn descriptors() -> Vec<u8> {
        let mut x = vec![14, 0x24, 0x01, 2, 0, 0, 0x81, 0, 3, 0, 0, 0, 1, 0]; // input header
        let mut yuy2 = vec![27, 0x24, 0x04, 1, 2];
        yuy2.extend(b"YUY2");
        yuy2.extend([0u8; 18]);
        x.extend(yuy2);
        x.extend(frame_desc(0x05, 1, 1920, 1080, &[166_666, 333_333]));
        x.extend(frame_desc(0x05, 2, 1280, 720, &[166_666]));
        x.extend([11, 0x24, 0x06, 2, 2, 0, 0, 0, 0, 0, 0]); // MJPEG format
        x.extend(frame_desc(0x07, 1, 1920, 1080, &[166_666]));
        x.extend(frame_desc(0x07, 2, 1280, 720, &[166_666, 333_333]));
        x
    }

    #[test]
    fn reads_modes_and_picks_the_right_one() {
        let modes = parse_modes(&descriptors());
        assert_eq!(modes.len(), 6);
        assert!(modes.contains(&Mode { format: 1, frame: 2, w: 1280, h: 720, interval: 166_666, mjpeg: false }));
        // 720p bend: uncompressed 720p60 beats 1080p60 (smallest that covers) and beats MJPEG (a tie on rate)
        let m = best_mode(&modes, 1280, 720).unwrap();
        assert_eq!((m.w, m.h, m.fps(), m.mjpeg), (1280, 720, 60, false));
        assert_eq!(m.describe(), "yuyv422 1280x720@60");
        // 1080p bend: needs the bigger one
        assert_eq!(best_mode(&modes, 1920, 1080).unwrap().w, 1920);
        // a USB 2 link: uncompressed only at 5 fps, so MJPEG at 60 wins
        let slow: Vec<Mode> = modes.iter().map(|m| if m.mjpeg { *m } else { Mode { interval: 2_000_000, ..*m } }).collect();
        assert!(best_mode(&slow, 1280, 720).unwrap().mjpeg);
    }

    #[test]
    fn payloads_become_frames() {
        let mode = Mode { format: 1, frame: 1, w: 4, h: 2, interval: 166_666, mjpeg: false };
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let mut a = Assembler::new(mode, tx);
        // frame 1 in three payloads, the last one marked end-of-frame
        a.payload(&[2, 0x80, 1, 2, 3, 4, 5, 6]);
        a.payload(&[12, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7, 8, 9, 10, 11, 12]); // a long header with timestamps
        a.payload(&[2, 0x82, 13, 14, 15, 16]);
        assert_eq!(rx.try_recv().unwrap(), (1..=16).collect::<Vec<u8>>());
        // frame 2 has no end mark: the frame id flipping ends it
        a.payload(&[2, 0x81, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9]);
        a.payload(&[2, 0x80, 1]);
        assert_eq!(rx.try_recv().unwrap().len(), 16);
        // a short frame and one flagged as damaged are dropped; empty and broken payloads are ignored
        a.payload(&[2, 0x82, 2]);
        a.payload(&[2, 0x41, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9]);
        a.payload(&[2, 0x03]);
        a.payload(&[]);
        a.payload(&[200, 0]);
        assert!(rx.try_recv().is_err());
        assert_eq!(a.frames.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_frame_that_never_ends_is_not_kept() {
        let mode = Mode { format: 1, frame: 1, w: 4, h: 2, interval: 166_666, mjpeg: false };
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let mut a = Assembler::new(mode, tx);
        // a device that sends picture bytes for ever, with no end mark and the frame id never changing
        for _ in 0..10_000 {
            a.payload(&[2, 0x80, 1, 2, 3, 4, 5, 6, 7, 8]);
            assert!(a.buf.len() <= 4 * 2 * 4, "the assembler kept {} bytes of an endless frame", a.buf.len());
        }
        a.payload(&[2, 0x82, 0]); // when it does end, that frame is dropped
        assert!(rx.try_recv().is_err());
        // and the next real frame still comes through
        a.payload(&[2, 0x83, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]);
        assert_eq!(rx.try_recv().unwrap(), (1..=16).collect::<Vec<u8>>());
    }
}
