//! uvc-probe [WxH]: open the first USB video device, list its modes, capture for three seconds and report.
//! A hardware check for the capture path Android uses (run it where a capture card is plugged in).
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

fn main() {
    let want = std::env::args().nth(1).unwrap_or("1920x1080".into());
    let (w, h) = want.split_once('x').map(|(w, h)| (w.parse().unwrap_or(1920), h.parse().unwrap_or(1080))).unwrap_or((1920, 1080));
    let (tx, rx) = sync_channel(4);
    let uvc = match bummy_uvc::Uvc::start_first(w, h, tx, |s| println!("stream ended: {s}")) {
        Ok(u) => u,
        Err(e) => {
            println!("failed: {e}");
            std::process::exit(1);
        }
    };
    println!("modes: {}", uvc.modes().iter().map(|m| m.describe()).collect::<Vec<_>>().join(", "));
    println!("using: {}   link: {}", uvc.mode.describe(), uvc.link);
    let (start, mut n, mut bytes, mut first) = (Instant::now(), 0u32, 0usize, None);
    while start.elapsed() < Duration::from_secs(3) {
        if let Ok(f) = rx.recv_timeout(Duration::from_millis(200)) {
            n += 1;
            bytes += f.len();
            first.get_or_insert_with(|| (f.len(), f[..8.min(f.len())].to_vec()));
        }
    }
    drop(uvc);
    match first {
        Some((len, head)) => println!("{n} frames in 3 s ({:.1} fps), {} MB/s, first frame {len} bytes starting {head:02x?}", n as f32 / 3.0, bytes / 3_000_000),
        None => println!("no frames arrived"),
    }
    std::process::exit(if n > 0 { 0 } else { 1 });
}
