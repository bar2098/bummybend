//! Self-test: runs 142 reference patches (every effect at two settings, plus combinations) through the real
//! GPU pipeline and compares each finished frame with a stored fingerprint.
//!
//! The fingerprints come from the original Python engine, which this engine was ported from and checked
//! against frame by frame. `cargo test` runs this where there is a GPU; `bummybend --selftest` runs it on a
//! packaged build.
use egui_wgpu::wgpu;

use crate::engine::{request_device, Engine};
use crate::meta::META;
use crate::patch::Patch;

const CASES: &str = include_str!("../data/golden.json");
const FINGERPRINTS: &[u8] = include_bytes!("../data/golden.bin");
/// A fingerprint is the picture's brightness on a grid of 16x16-pixel cells. Different GPUs round a little
/// differently, so cells may be off by a few levels; a broken effect is off by far more.
const MAX_MEAN_DIFF: f32 = 3.0;

pub struct Report {
    pub gpu: String,
    pub passed: usize,
    pub failed: Vec<String>,
    pub worst: (f32, String),
}

impl Report {
    pub fn ok(&self) -> bool {
        self.failed.is_empty() && self.passed > 0
    }
    pub fn summary(&self) -> String {
        format!("{}: {} of {} reference patches match (largest difference {:.2} of 255, in '{}'){}", self.gpu, self.passed,
                self.passed + self.failed.len(), self.worst.0, self.worst.1,
                if self.failed.is_empty() { String::new() } else { format!("\nFAILED: {}", self.failed.join(", ")) })
    }
}

/// A deterministic moving test picture (the same one the reference frames were made from).
pub fn test_frames(w: u32, h: u32, n: u32) -> Vec<Vec<u8>> {
    (0..n).map(|k| {
        let mut f = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let r = (x * 255 / w + k * 3) % 256;
                let blk = (((x / 16) + (y / 16) + k) % 2) * 40;
                f.extend([(r + blk).min(255) as u8, ((y * 255 / h) % 256) as u8, (((x ^ y) + k * 5) % 256) as u8, 255]);
            }
        }
        f
    }).collect()
}

fn fingerprint(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (cw, ch) = (w / 16, h / 16);
    let mut out = Vec::with_capacity((cw * ch) as usize);
    for cy in 0..ch {
        for cx in 0..cw {
            let mut sum = 0u32;
            for y in cy * 16..cy * 16 + 16 {
                for x in cx * 16..cx * 16 + 16 {
                    let i = ((y * w + x) * 4) as usize;
                    sum += rgba[i] as u32 + rgba[i + 1] as u32 + rgba[i + 2] as u32;
                }
            }
            out.push((sum as f64 / (256.0 * 3.0) + 0.5).floor().clamp(0.0, 255.0) as u8);
        }
    }
    out
}

/// Run the reference patches on an open GPU device. `only`: one case name, or None for all.
pub fn run(device: &wgpu::Device, queue: &wgpu::Queue, gpu: String, only: Option<&str>) -> Report {
    let index: serde_json::Value = serde_json::from_str(CASES).expect("golden.json");
    let (w, h) = (index["w"].as_u64().unwrap() as u32, index["h"].as_u64().unwrap() as u32);
    let (n, first) = (index["frames"].as_u64().unwrap() as u32, index["first_frame"].as_u64().unwrap());
    let frames = test_frames(w, h, n);
    let rows: Vec<&[u8]> = frames[n as usize - 1].chunks((w * 4) as usize).collect();
    let second: Vec<u8> = rows.iter().rev().flat_map(|r| r.iter().copied()).collect(); // the last frame, upside down
    let audio: Vec<f32> = (0..META.c.AUDIO_N).map(|i| (0.6 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 48000.0).sin()) as f32).collect();
    let cell_count = ((w / 16) * (h / 16)) as usize;
    let mut rep = Report { gpu, passed: 0, failed: Vec::new(), worst: (0.0, String::new()) };
    let mut eng = Engine::new(device.clone(), queue.clone());
    eng.configure(w, h);
    for (i, case) in index["cases"].as_array().unwrap().iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let mut p = Patch::default();
        p.apply(&case["patch"]);
        eng.reset(); // no state carried between cases
        eng.upload2(&second);
        eng.set_audio(&audio);
        let mut bent = false;
        for (k, f) in frames.iter().enumerate() {
            eng.upload(f);
            let mut enc = device.create_command_encoder(&Default::default());
            bent = eng.run(&mut enc, &p, first + k as u64);
            queue.submit([enc.finish()]);
        }
        let img = if bent { eng.read_bent() } else { frames[n as usize - 1].clone() };
        let got = fingerprint(&img, w, h);
        let want = &FINGERPRINTS[i * cell_count..(i + 1) * cell_count];
        let mean = got.iter().zip(want).map(|(a, b)| a.abs_diff(*b) as f32).sum::<f32>() / cell_count as f32;
        if mean > rep.worst.0 {
            rep.worst = (mean, name.to_string());
        }
        if mean <= MAX_MEAN_DIFF { rep.passed += 1 } else { rep.failed.push(format!("{name} (off by {mean:.1})")) }
    }
    rep
}

/// The fingerprint (hex) of one ad-hoc patch, e.g. `{"enc": "s16le", "drive": 0.6}`: for comparing two GPUs.
pub fn fingerprint_of(patch_json: &str) -> Result<String, String> {
    let patch: serde_json::Value = serde_json::from_str(patch_json).map_err(|e| e.to_string())?;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let (_adapter, device, queue) = crate::block_on(request_device(&instance, None))?;
    let (w, h, n, first) = (256, 144, 4, 500u64);
    let frames = test_frames(w, h, n);
    let rows: Vec<&[u8]> = frames[n as usize - 1].chunks((w * 4) as usize).collect();
    let second: Vec<u8> = rows.iter().rev().flat_map(|r| r.iter().copied()).collect();
    let mut p = Patch::default();
    p.apply(&patch);
    let mut eng = Engine::new(device.clone(), queue.clone());
    eng.configure(w, h);
    eng.upload2(&second);
    let mut bent = false;
    for (k, f) in frames.iter().enumerate() {
        eng.upload(f);
        let mut enc = device.create_command_encoder(&Default::default());
        bent = eng.run(&mut enc, &p, first + k as u64);
        queue.submit([enc.finish()]);
    }
    let img = if bent { eng.read_bent() } else { frames[n as usize - 1].clone() };
    Ok(fingerprint(&img, w, h).iter().map(|b| format!("{b:02x}")).collect())
}

/// Time every effect on its own at a real resolution: milliseconds of GPU time per frame, slowest first.
/// `progress` hears each effect's name before it runs (so a log shows which one was running if a GPU
/// driver falls over). The first entry is the pipeline with one cheap effect on (the fixed cost).
pub fn bench(w: u32, h: u32, only: Option<&str>, mut progress: impl FnMut(&str)) -> Result<Vec<(String, f32)>, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let (_adapter, device, queue) = crate::block_on(request_device(&instance, None))?;
    let frames = test_frames(w, h, 2);
    let mut eng = Engine::new(device.clone(), queue.clone());
    eng.configure(w, h);
    let mut run = |eng: &mut Engine, p: &Patch, n: u64| -> f32 {
        eng.reset();
        eng.upload2(&frames[1]);
        // two frames to warm up (first-use allocations), then timed frames, each waited for
        let mut total = 0.0;
        for k in 0..n + 2 {
            eng.upload(&frames[(k % 2) as usize]);
            let t = std::time::Instant::now();
            let mut enc = device.create_command_encoder(&Default::default());
            eng.run(&mut enc, p, 500 + k);
            queue.submit([enc.finish()]);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            if k >= 2 {
                total += t.elapsed().as_secs_f32() * 1000.0;
            }
        }
        total / n as f32
    };
    let mut base = Patch::default();
    base.set("xor", 0.01);
    progress("(pipeline)");
    let pipeline = run(&mut eng, &base, 6);
    let mut out = vec![("(pipeline: decode + encode + pack)".to_string(), pipeline)];
    let mut rows = Vec::new();
    for e in &META.effects {
        if META.set("CPU_STAGE").contains(&e.id) || only.is_some_and(|o| o != e.id) {
            continue;
        }
        progress(&e.id);
        let mut p = Patch::default();
        p.set(&e.id, 1.0);
        rows.push((e.id.clone(), run(&mut eng, &p, 4)));
    }
    rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    out.extend(rows);
    Ok(out)
}

/// Open the best GPU and run the self-test. Err = no usable GPU on this machine.
pub fn run_headless(only: Option<&str>) -> Result<Report, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let (adapter, device, queue) = crate::block_on(request_device(&instance, None))?;
    let info = adapter.get_info();
    let gpu = format!("{} ({:?}, f16 {})", info.name, info.backend, if device.features().contains(wgpu::Features::SHADER_F16) { "on" } else { "off" });
    Ok(run(&device, &queue, gpu, only))
}
