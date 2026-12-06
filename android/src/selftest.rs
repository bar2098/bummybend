//! Runs the self-test from `adb shell` (see android/README.md): bummy-selftest [case] | --fingerprint '{"patch": ...}'
fn main() {
    #[cfg(target_os = "android")]
    {
        let only = std::env::args().nth(1);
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
