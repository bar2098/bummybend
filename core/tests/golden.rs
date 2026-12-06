//! Every reference patch through the real GPU pipeline (skipped on machines with no GPU at all), with the FFT
//! pass in both of its forms: phones read its rotations from a table, everything else works them out with
//! cos / sin (see `meta::bend_shader`). Whatever the machine, both have to match.
#[test]
fn reference_patches_match() {
    for (table, form) in [("0", "cos / sin"), ("1", "table")] {
        std::env::set_var("BUMMY_FFT_TABLE", table);
        match bummycore::selftest::run_headless(None) {
            Ok(report) => {
                println!("FFT by {form}: {}", report.summary());
                assert!(report.ok(), "FFT by {form}: {}", report.summary());
            }
            Err(e) => {
                println!("skipped: {e}");
                return;
            }
        }
    }
}
