//! Check the Rust engine against the Python one: same per-frame numbers, same finished frames.
//!     .venv/bin/python mobile/tools/export.py --golden build/golden
//!     cargo run -p desktop --release -- --golden ../build/golden
use std::path::Path;

use bummycore::derived::Derived;
use bummycore::engine::{request_device, Engine};
use bummycore::meta::META;
use bummycore::patch::Patch;
use bummycore::wgpu;

pub fn run(dir: &Path, only: Option<&str>) -> bool {
    let index: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("cases.json")).expect("cases.json")).unwrap();
    let (w, h) = (index["w"].as_u64().unwrap() as u32, index["h"].as_u64().unwrap() as u32);
    let (nframes, first) = (index["frames"].as_u64().unwrap() as usize, index["first_frame"].as_u64().unwrap());
    let frames = std::fs::read(dir.join("frames.bin")).unwrap();
    let second = std::fs::read(dir.join("second.bin")).unwrap();
    let audio: Vec<f32> = bytemuck_f32(&std::fs::read(dir.join("audio.bin")).unwrap());
    let fsize = (w * h * 4) as usize;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let (adapter, device, queue) = pollster_block(request_device(&instance, None)).expect("GPU");
    let info = adapter.get_info();
    println!("golden test on {} ({:?}), f16={}", info.name, info.backend, device.features().contains(wgpu::Features::SHADER_F16));

    let c = &META.c;
    let (mut ok_n, mut bad) = (0, Vec::new());
    for case in index["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        if only.is_some_and(|o| o != name) {
            continue;
        }
        let mut p = Patch::default();
        p.apply(&case["patch"]);
        let want_params = std::fs::read(dir.join(format!("{name}.params"))).unwrap();
        let want_img = std::fs::read(dir.join(format!("{name}.rgba"))).unwrap();
        let per = c.FX_VEC4 * 16 + 1024 + c.TAPS * 8;

        let mut eng = Engine::new(device.clone(), queue.clone());
        eng.configure(w, h);
        eng.upload2(&second);
        eng.set_audio(&audio);
        let needs_hist = p.any_on(META.set("NEEDS_HIST"));
        let mut param_err = 0f32;
        let mut worst = String::new();
        let mut bent = false;
        for k in 0..nframes {
            eng.upload(&frames[k * fsize..(k + 1) * fsize]);
            let hc = if needs_hist { (k + 1).min(c.HMAX) } else { eng.hcount };
            let d = Derived::new(&p, w, h, first + k as u64, hc);
            let mut got: Vec<f32> = d.fx.iter().flatten().copied().collect();
            got.extend(&d.decode);
            got.extend(d.taps.iter().flatten());
            let want = bytemuck_f32(&want_params[k * per..(k + 1) * per]);
            for (i, (g, w_)) in got.iter().zip(&want).enumerate() {
                let e = (g - w_).abs() / w_.abs().max(1.0);
                if e > param_err {
                    param_err = e;
                    worst = format!("value {i} (slot {}): rust {g} python {w_}", i / 8);
                }
            }
            let mut enc = device.create_command_encoder(&Default::default());
            bent = eng.run(&mut enc, &p, first + k as u64);
            queue.submit([enc.finish()]);
        }
        let img = if bent { eng.read_bent() } else { frames[(nframes - 1) * fsize..nframes * fsize].to_vec() };
        let (mut differ, mut maxd) = (0usize, 0u8);
        for (a, b) in img.iter().zip(&want_img) {
            let dd = a.abs_diff(*b);
            maxd = maxd.max(dd);
            if dd > 2 {
                differ += 1;
            }
        }
        let frac = differ as f64 / img.len() as f64;
        let pass = param_err < 1e-5 && frac < 0.002 && img.len() == want_img.len();
        if pass {
            ok_n += 1;
        } else {
            println!("FAIL {name:22} params off by {param_err:.2e} [{worst}]  pixels differing {:.3}% (max {maxd})", frac * 100.0);
            bad.push(name.to_string());
        }
    }
    println!("{ok_n} cases match the Python engine, {} differ", bad.len());
    bad.is_empty()
}

fn bytemuck_f32(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}

/// Minimal block_on: the futures here resolve without needing a reactor.
fn pollster_block<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn raw() -> RawWaker {
        fn no(_: *const ()) {}
        fn clone(_: *const ()) -> RawWaker {
            raw()
        }
        static VT: RawWakerVTable = RawWakerVTable::new(clone, no, no, no);
        RawWaker::new(std::ptr::null(), &VT)
    }
    let waker = unsafe { Waker::from_raw(raw()) };
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
