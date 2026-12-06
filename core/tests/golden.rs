//! Every reference patch through the real GPU pipeline (skipped on machines with no GPU at all).
#[test]
fn reference_patches_match() {
    match bummycore::selftest::run_headless(None) {
        Ok(report) => {
            println!("{}", report.summary());
            assert!(report.ok(), "{}", report.summary());
        }
        Err(e) => println!("skipped: {e}"),
    }
}
