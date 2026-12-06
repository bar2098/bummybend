//! Runs the self-test from `adb shell` (see android/README.md): bummy-selftest [case] | --fingerprint '{"patch": ...}'
fn main() {
    #[cfg(target_os = "android")]
    {
        let only = std::env::args().nth(1);
        if only.as_deref() == Some("--bench") {
            // every effect alone at a real resolution: bummy-selftest --bench 1920x1080 [effect]
            let res = std::env::args().nth(2).unwrap_or("1920x1080".into());
            let (w, h) = res.split_once('x').map(|(w, h)| (w.parse().unwrap_or(1920), h.parse().unwrap_or(1080))).unwrap_or((1920, 1080));
            let one = std::env::args().nth(3);
            use std::io::Write;
            match bummycore::selftest::bench(w, h, one.as_deref(), |name| {
                print!("{name} ");
                let _ = std::io::stdout().flush();
            }) {
                Ok(rows) => {
                    println!();
                    for (name, ms) in rows {
                        println!("{ms:8.1} ms  {name}");
                    }
                }
                Err(e) => println!("no usable GPU: {e}"),
            }
            return;
        }
        if only.as_deref() == Some("--jpeg") {
            // the JPEG effect's CPU time for one frame: bummy-selftest --jpeg
            for (w, h) in [(960, 540), (1280, 720), (1920, 1080)] {
                println!("JPEG effect {w}x{h}: {:.1} ms a frame (RGB), {:.1} ms (YUV)", bummycore::jpeg::bench(w, h, false, 40), bummycore::jpeg::bench(w, h, true, 40));
            }
            return;
        }
        if only.as_deref() == Some("--h264") {
            // the H.264 stage's CPU time for one frame (encode + decode): bummy-selftest --h264
            for (w, h) in [(960, 540), (1280, 720), (1920, 1080)] {
                match (bummycore::h264::bench(w, h, false, 60), bummycore::h264::bench(w, h, true, 60)) {
                    (Ok(rgb), Ok(yuv)) => println!("H.264 stage {w}x{h}: {rgb:.1} ms a frame (RGB), {yuv:.1} ms (YUV)"),
                    (a, b) => println!("H.264 stage {w}x{h}: {}", a.err().or(b.err()).unwrap_or_default()),
                }
            }
            return;
        }
        if only.as_deref() == Some("--fingerprint") {
            println!("{}", bummycore::selftest::fingerprint_of(&std::env::args().nth(2).unwrap_or_default()).unwrap_or_else(|e| e));
            return;
        }
        match bummycore::selftest::run_headless(only.as_deref()) {
            Ok(r) => {
                println!("{}", r.summary());
                std::process::exit(if r.ok() { 0 } else { 1 });
            }
            Err(e) => {
                println!("no usable GPU: {e}");
                std::process::exit(2);
            }
        }
    }
}
