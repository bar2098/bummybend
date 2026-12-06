//! Pictures for the docs, made by the real engine and the real UI with no window:
//!
//!   bummybend --still OUT.png --source CLIP [--at SECONDS] [--res WxH] [--patch '{"phaser":0.9}']
//!       one bent frame of a video (a dozen frames are run first, so echoes and feedback have built up)
//!   bummybend --ui-shot OUT.png --source CLIP [--size 1280x760] [--scale 2] [--tab MOD] [--patch JSON]
//!       the controls, laid out at any screen size (phone, tablet, desktop), with the clip playing
use std::path::Path;
use std::process::{Command, Stdio};

use bummycore::app::App;
use bummycore::engine::{request_device, Engine};
use bummycore::meta::META;
use bummycore::patch::Patch;
use bummycore::wgpu;

fn size(s: &str, default: (u32, u32)) -> (u32, u32) {
    s.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or(default)
}

/// `n` consecutive RGBA frames of a video at `w` x `h`, starting `at` seconds in.
fn frames(source: &str, at: f32, w: u32, h: u32, n: usize) -> Result<Vec<Vec<u8>>, String> {
    let vf = format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bilinear,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,format=rgba");
    let out = Command::new(crate::source::ffmpeg())
        .args(["-v", "error", "-ss", &at.to_string(), "-i", source, "-frames:v", &n.to_string(), "-vf", &vf, "-f", "rawvideo", "-"])
        .stdin(Stdio::null()).output().map_err(|e| format!("ffmpeg: {e}"))?;
    let one = (w * h * 4) as usize;
    let got: Vec<Vec<u8>> = out.stdout.chunks_exact(one).map(<[u8]>::to_vec).collect();
    if got.is_empty() { Err(format!("no frames from {source}: {}", String::from_utf8_lossy(&out.stderr).trim())) } else { Ok(got) }
}

fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(rgba)).map_err(|e| e.to_string())
}

fn gpu() -> Result<(wgpu::Device, wgpu::Queue), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let (_adapter, device, queue) = bummycore::block_on(request_device(&instance, None))?;
    Ok((device, queue))
}

pub fn still(out: &str, source: &str, at: f32, res: &str, patch: Option<&str>) -> Result<(), String> {
    let (w, h) = size(res, (1920, 1080));
    let mut p = Patch::default();
    if let Some(json) = patch {
        p.apply(&serde_json::from_str(json).map_err(|e| format!("--patch: {e}"))?);
    }
    let clip = frames(source, at, w, h, 12)?;
    let (device, queue) = gpu()?;
    let mut eng = Engine::new(device.clone(), queue.clone());
    eng.configure(w, h);
    // JPEG BYTE CORRUPTION sits before the engine, as in the app
    let mut jpeg = p.on("jpeg").then(|| (bummycore::jpeg::Codec::new(w, h, false), bummycore::jpeg::Rng(bummycore::jpeg::SEED)));
    let (mut bent, mut last) = (false, Vec::new());
    for (k, f) in clip.iter().enumerate() {
        let mut f = f.clone();
        if let Some((codec, rng)) = &mut jpeg {
            codec.damage(&mut f, p.g("jpeg"), bummycore::jpeg::quality(p.g("jpeg_x")), rng);
        }
        eng.upload(&f);
        let mut enc = device.create_command_encoder(&Default::default());
        bent = eng.run(&mut enc, &p, 1000 + k as u64);
        queue.submit([enc.finish()]);
        last = f;
    }
    let img = if bent { eng.read_bent() } else { last };
    save_png(Path::new(out), w, h, &img)
}

#[allow(clippy::too_many_arguments)]
pub fn ui(out: &str, source: &str, at: f32, screen: &str, scale: f32, tab: Option<&str>, patch: Option<&str>, phone: bool, learn: Option<&str>) -> Result<(), String> {
    let (pw, ph) = size(screen, (1280, 760));
    // the surface in pixels; its width a multiple of 64 so rows need no padding when read back
    let (w, h) = ((((pw as f32 * scale) as u32 + 63) / 64) * 64, (ph as f32 * scale) as u32);
    let (device, queue) = gpu()?;
    let dir = std::env::temp_dir().join(format!("bummybend-shot-{}", std::process::id()));
    let mut app = App::new(device.clone(), queue.clone(), wgpu::TextureFormat::Rgba8Unorm, dir.clone());
    if let Some(json) = patch {
        app.model.patch.apply(&serde_json::from_str(json).map_err(|e| format!("--patch: {e}"))?);
    }
    if phone {
        app.model.single_window = true;
        app.model.hidden = bummycore::app::phone_hidden();
    } else {
        app.model.monitors = vec!["built-in  1280x800 @ 90 Hz".into(), "HDMI  1920x1080 @ 60 Hz".into()];
    }
    if let Some(t) = tab {
        app.model.tab = META.groups.iter().position(|g| g.key == t || g.tab == t).map_or(0, |i| i + 1);
    }
    if let Some(target) = learn {
        // MIDI learn mode with one control picked, e.g. --learn P:phaser
        app.model.set_learn_mode(true);
        app.model.midi.learn(target);
    }
    let label = Path::new(source).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    app.model.target = source.to_string();
    app.model.stats.source = label;
    let (bw, bh, _) = app.frame_format();
    let clip = frames(source, at, bw, bh, 40)?;
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&Default::default());
    // run for a little over a second at the real pace, so the numbers on screen are measured ones
    let start = std::time::Instant::now();
    for k in 0..75usize {
        if k % 2 == 0 {
            app.push_frame(clip[(k / 2) % clip.len()].clone());
        }
        app.bend(0, 0);
        let mut enc = device.create_command_encoder(&Default::default());
        let extra = app.draw_controls(&mut enc, &view, [w, h], scale);
        queue.submit(extra.into_iter().chain([enc.finish()]));
        std::thread::sleep((std::time::Duration::from_micros(16_667) * (k as u32 + 1)).saturating_sub(start.elapsed()));
    }
    if std::env::var_os("BUMMY_SHOT_STATS").is_some() {
        let st = &app.model.stats;
        println!("out {:.1} fps  in {:.1} fps  gpu {:.1} ms  late {}", st.out_fps, st.in_fps, st.gpu_ms, st.late);
    }
    let buf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) } },
                               wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
    queue.submit([enc.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    let data = buf.slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec();
    let _ = std::fs::remove_dir_all(&dir);
    save_png(Path::new(out), w, h, &data)
}
